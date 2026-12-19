//! Non-linear animation sequencer for the editor host process.
//!
//! The animation panel works like a small video/animation editor: tracks for
//! skeletal clips, actor transforms and the camera; clips live on a timeline
//! with start/duration, can be selected, moved, trimmed, duplicated and
//! deleted; clips carry keyframes that can be dragged; a playhead scrubs the
//! sequence and drives the viewport process via the host protocol.

use serde::{Deserialize, Serialize};

use crate::editor_protocol::ViewportCamera;

/// Schema identifier written into `*.motion.json` files.
pub const ANIMATION_SCHEMA: &str = "trit-animation 1";

/// Interpolation from one keyframe to the next.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum KeyInterp {
    /// Straight linear segments (default).
    #[default]
    Linear,
    /// Hold the left key value until the next key time.
    Stepped,
    /// Smoothstep ease-in/ease-out between keys.
    Ease,
    /// Cubic bezier with per-channel tangent handles.
    Bezier,
    /// Auto-clamped monotone cubic: tangents follow neighbouring slopes,
    /// become flat at local extrema and at the first/last key so the curve
    /// never overshoots between keys.
    AutoClamped,
}

impl KeyInterp {
    /// Whether the mode is the default linear interpolation.
    pub fn is_linear(&self) -> bool {
        *self == Self::Linear
    }

    /// Label used by the curve editor.
    pub fn label(self, has_font: bool) -> &'static str {
        match (self, has_font) {
            (Self::Linear, true) => "直线",
            (Self::Linear, false) => "LINEAR",
            (Self::Stepped, true) => "阶梯",
            (Self::Stepped, false) => "STEP",
            (Self::Ease, true) => "缓动",
            (Self::Ease, false) => "EASE",
            (Self::Bezier, true) => "贝塞尔",
            (Self::Bezier, false) => "BEZIER",
            (Self::AutoClamped, true) => "钳制",
            (Self::AutoClamped, false) => "CLAMP",
        }
    }
}

/// Whole-curve presets applied to the selected keyframes (or every keyframe
/// when nothing is selected) of the current curve channel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CurveTemplate {
    /// Straight segments.
    #[default]
    Linear,
    /// Smoothstep ease-in/ease-out on every key.
    Smooth,
    /// Fast start, soft landing bezier handles (ease-out).
    EaseOut,
    /// Overshooting bezier handles that rise past the target and settle back.
    Bounce,
    /// Hold each key value until the next key.
    Stepped,
    /// Monotone auto-clamped hermite curve (no overshoot).
    AutoClamped,
}

impl CurveTemplate {
    /// Cycle order used by the editor template chip.
    pub const ALL: [CurveTemplate; 6] = [
        Self::Linear,
        Self::Smooth,
        Self::EaseOut,
        Self::Bounce,
        Self::Stepped,
        Self::AutoClamped,
    ];

    /// Next template in the cycle.
    pub fn next(self) -> Self {
        let index = Self::ALL.iter().position(|t| *t == self).unwrap_or(0);
        Self::ALL[(index + 1) % Self::ALL.len()]
    }

    /// Label used by the template chip.
    pub fn label(self, has_font: bool) -> &'static str {
        match (self, has_font) {
            (Self::Linear, true) => "线性",
            (Self::Linear, false) => "LINEAR",
            (Self::Smooth, true) => "平滑",
            (Self::Smooth, false) => "SMOOTH",
            (Self::EaseOut, true) => "缓出",
            (Self::EaseOut, false) => "EASE OUT",
            (Self::Bounce, true) => "弹跳",
            (Self::Bounce, false) => "BOUNCE",
            (Self::Stepped, true) => "阶梯",
            (Self::Stepped, false) => "STEP",
            (Self::AutoClamped, true) => "钳制",
            (Self::AutoClamped, false) => "CLAMP",
        }
    }
}

/// Shape of the fade ramp used when two clips overlap on one track.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FadeCurve {
    /// Straight linear ramp (default).
    #[default]
    Linear,
    /// Smoothstep ease-in-out (`u²(3 - 2u)`).
    Smooth,
    /// Quadratic ease-in (`u²`), so the outgoing clip holds longer.
    EaseIn,
    /// Quadratic ease-out (`1 - (1 - u)²`), so the incoming clip arrives fast.
    EaseOut,
}

impl FadeCurve {
    /// Whether the curve is the default linear ramp.
    pub fn is_linear(&self) -> bool {
        *self == Self::Linear
    }

    /// Next curve in the toolbar cycle.
    pub fn next(self) -> Self {
        match self {
            Self::Linear => Self::Smooth,
            Self::Smooth => Self::EaseIn,
            Self::EaseIn => Self::EaseOut,
            Self::EaseOut => Self::Linear,
        }
    }

    /// Shape factor applied to a `0..=1` fade progress.
    pub fn apply(self, progress: f32) -> f32 {
        let u = progress.clamp(0.0, 1.0);
        match self {
            Self::Linear => u,
            Self::Smooth => u * u * (3.0 - 2.0 * u),
            Self::EaseIn => u * u,
            Self::EaseOut => 1.0 - (1.0 - u) * (1.0 - u),
        }
    }

    /// Label used by the toolbar chip and the crossfade pill.
    pub fn label(self, has_font: bool) -> &'static str {
        match (self, has_font) {
            (Self::Linear, true) => "直线",
            (Self::Linear, false) => "LINEAR",
            (Self::Smooth, true) => "平滑",
            (Self::Smooth, false) => "SMOOTH",
            (Self::EaseIn, true) => "缓入",
            (Self::EaseIn, false) => "EASE IN",
            (Self::EaseOut, true) => "缓出",
            (Self::EaseOut, false) => "EASE OUT",
        }
    }
}

fn handles5_are_empty(handles: &[[f32; 4]; 5]) -> bool {
    handles.iter().all(|handle| *handle == [0.0; 4])
}

fn handles6_are_empty(handles: &[[f32; 4]; 6]) -> bool {
    handles.iter().all(|handle| *handle == [0.0; 4])
}

/// Keyframe of an actor transform clip (clip-local seconds).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct TransformKey {
    /// Clip-local time in seconds.
    pub time_s: f32,
    /// World position in millimetres.
    pub position_mm: [f32; 3],
    /// Yaw rotation in degrees.
    pub yaw_deg: f32,
    /// Uniform scale.
    pub scale: f32,
    /// Interpolation from this key to the next key.
    #[serde(default, skip_serializing_if = "KeyInterp::is_linear")]
    pub interp: KeyInterp,
    /// Per-channel bezier handles `[in_t, in_v, out_t, out_v]` for channels
    /// `[x, y, z, yaw, scale]`; zero dt means an automatic flat handle.
    #[serde(default, skip_serializing_if = "handles5_are_empty")]
    pub handles: [[f32; 4]; 5],
}

/// Keyframe of a camera clip (clip-local seconds).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct CameraKey {
    /// Clip-local time in seconds.
    pub time_s: f32,
    /// Camera pose at this key.
    pub camera: ViewportCamera,
    /// Interpolation from this key to the next key.
    #[serde(default, skip_serializing_if = "KeyInterp::is_linear")]
    pub interp: KeyInterp,
    /// Per-channel bezier handles `[in_t, in_v, out_t, out_v]` for channels
    /// `[target x, target y, target z, yaw, pitch, distance]`.
    #[serde(default, skip_serializing_if = "handles6_are_empty")]
    pub handles: [[f32; 4]; 6],
}

/// What a timeline clip animates.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClipKind {
    /// Plays a skinned model's clip 0 while active. Overlapping skeleton clips
    /// on the same actor crossfade their poses by sampling two clocks
    /// (clip A and clip B) in the renderer's GPU skinning palette.
    Skeleton {
        /// Actor whose model supplies the clip.
        actor_id: u64,
        /// Display name of the clip (for example `SentinelSway`).
        clip_name: String,
        /// Source clip duration in seconds.
        source_duration_s: f32,
        /// Slip offset into the source cycle in seconds (`0..source_duration_s`).
        #[serde(default)]
        source_in_s: f32,
    },
    /// Interpolates actor transform keyframes while active.
    Transform {
        /// Target actor id.
        actor_id: u64,
        /// Keyframes sorted by `time_s`.
        keys: Vec<TransformKey>,
    },
    /// Interpolates camera keyframes while active.
    Camera {
        /// Keyframes sorted by `time_s`.
        keys: Vec<CameraKey>,
    },
    /// Audio waveform clip (no effect on 3D sampling; edited and drawn as a
    /// waveform track in the sequencer).
    Audio {
        /// Built-in clip name (for example `sentinel_hum`).
        clip_name: String,
        /// Source clip duration in seconds.
        source_duration_s: f32,
        /// Slip offset into the source cycle in seconds.
        #[serde(default)]
        source_in_s: f32,
    },
    /// Video clip (decoded by the editor's video library; drawn as a filmstrip
    /// track and sampled by the preview/export UI, no effect on 3D sampling).
    Video {
        /// Library video id (for example `sentinel_scan`).
        clip_name: String,
        /// Source clip duration in seconds.
        source_duration_s: f32,
        /// Slip offset into the source cycle in seconds.
        #[serde(default)]
        source_in_s: f32,
    },
}

impl ClipKind {
    /// Keyframe times (clip-local seconds) shown as diamonds in the timeline.
    pub fn key_times(&self) -> Vec<f32> {
        match self {
            Self::Skeleton { .. } | Self::Audio { .. } | Self::Video { .. } => Vec::new(),
            Self::Transform { keys, .. } => keys.iter().map(|key| key.time_s).collect(),
            Self::Camera { keys } => keys.iter().map(|key| key.time_s).collect(),
        }
    }

    /// Number of editable keyframes.
    pub fn key_count(&self) -> usize {
        match self {
            Self::Skeleton { .. } | Self::Audio { .. } | Self::Video { .. } => 0,
            Self::Transform { keys, .. } => keys.len(),
            Self::Camera { keys } => keys.len(),
        }
    }

    /// Number of curve channels (`x/y/z/yaw/scale` or camera channels).
    pub fn channel_count(&self) -> usize {
        match self {
            Self::Skeleton { .. } | Self::Audio { .. } | Self::Video { .. } => 0,
            Self::Transform { .. } => 5,
            Self::Camera { .. } => 6,
        }
    }

    /// Human labels for the curve channels.
    pub fn channel_labels(&self) -> &'static [&'static str] {
        match self {
            Self::Skeleton { .. } | Self::Audio { .. } | Self::Video { .. } => &[],
            Self::Transform { .. } => &["X", "Y", "Z", "朝向", "缩放"],
            Self::Camera { .. } => &["目标X", "目标Y", "目标Z", "朝向", "俯仰", "距离"],
        }
    }

    /// Value of a key on a channel.
    pub fn key_channel_value(&self, key_index: usize, channel: usize) -> Option<f32> {
        match self {
            Self::Skeleton { .. } | Self::Audio { .. } | Self::Video { .. } => None,
            Self::Transform { keys, .. } => keys
                .get(key_index)
                .and_then(|key| (channel < 5).then(|| transform_channel_value(key, channel))),
            Self::Camera { keys } => keys
                .get(key_index)
                .and_then(|key| (channel < 6).then(|| camera_channel_value(key, channel))),
        }
    }
}

/// One clip on a timeline track.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SequenceClip {
    /// Stable clip id.
    pub id: u64,
    /// Display name drawn inside the clip.
    pub name: String,
    /// Timeline start in seconds.
    pub start_s: f32,
    /// Timeline duration in seconds.
    pub duration_s: f32,
    /// Crossfade ramp shape when this clip is the incoming clip of an overlap.
    #[serde(default, skip_serializing_if = "FadeCurve::is_linear")]
    pub fade_curve: FadeCurve,
    /// Animated content.
    pub kind: ClipKind,
}

impl SequenceClip {
    /// Timeline end in seconds.
    pub fn end_s(&self) -> f32 {
        self.start_s + self.duration_s
    }
}

/// Track category (drives color and labels in the timeline UI).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TrackKind {
    /// Skeletal clip track.
    Skeleton,
    /// Actor transform track.
    Transform,
    /// Camera track.
    Camera,
    /// Audio waveform track (clip-name references to built-in synth clips).
    Audio,
    /// Video filmstrip track (clip-name references decoded library videos).
    Video,
}

/// One timeline track.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SequenceTrack {
    /// Stable track id.
    pub id: u64,
    /// Track header label.
    pub name: String,
    /// Track category.
    pub kind: TrackKind,
    /// Actor this track drives, when applicable.
    pub actor_id: Option<u64>,
    /// Clips sorted by start time.
    pub clips: Vec<SequenceClip>,
}

/// Transform sampled from a transform clip at the playhead.
#[derive(Clone, Debug, PartialEq)]
pub struct SampledTransform {
    /// Actor id.
    pub actor_id: u64,
    /// Interpolated world position in millimetres.
    pub position_mm: [f32; 3],
    /// Interpolated yaw in degrees.
    pub yaw_deg: f32,
    /// Interpolated uniform scale.
    pub scale: f32,
}

/// Maximum number of simultaneous skeleton clips blended for one actor; the
/// renderer's GPU skinning shader blends up to four pose palettes per vertex.
pub const MAX_SKELETON_BLEND_POSES: usize = 4;

/// One pose of a multi-clip skeletal blend: clip-local sample clock and
/// normalized weight (`weights` across a blend sum to `1`).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SampledSkeletonPose {
    /// Active skeleton clip id.
    pub clip_id: u64,
    /// Clip-local sample clock in seconds.
    pub time_s: f32,
    /// Normalized blend weight in `0..=1`.
    pub weight: f32,
}

/// Multi-clip skeletal pose blend for one actor: up to
/// [`MAX_SKELETON_BLEND_POSES`] overlapping skeleton clips, each sampled at its
/// own clip-local clock and blended by normalized weight (`poses[..pose_count]`
/// sum to `1`, dominant pose first). The legacy `clip_a`/`clip_b`/`time_*`/
/// `weight_b` fields mirror the first two slots (`weight_b` is the normalized
/// weight of pose B when two clips overlap).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SampledSkeletonBlend {
    /// Actor whose model is skinned with the blended pose.
    pub actor_id: u64,
    /// Id of the dominant active skeleton clip (pose A).
    pub clip_a: u64,
    /// Id of the second active skeleton clip (pose B).
    pub clip_b: u64,
    /// Clip-local sample time for pose A in seconds.
    pub time_a_s: f32,
    /// Clip-local sample time for pose B in seconds.
    pub time_b_s: f32,
    /// Blend weight of pose B in `0..=1`.
    pub weight_b: f32,
    /// Poses in dominant-first order; entries beyond `pose_count` are zeroed.
    pub poses: [SampledSkeletonPose; MAX_SKELETON_BLEND_POSES],
    /// Number of valid entries in `poses` (`2..=4`).
    pub pose_count: usize,
}

impl SampledSkeletonBlend {
    /// Valid poses in dominant-first order.
    pub fn active_poses(&self) -> &[SampledSkeletonPose] {
        &self.poses[..self.pose_count.min(MAX_SKELETON_BLEND_POSES)]
    }
}

/// `(clip id, normalized weight, clip-local sample time)` for one active
/// skeleton clip while accumulating a [`SequenceSample`].
type SkeletonClipSample = (u64, f32, f32);

/// Everything the sequencer drives at the current playhead.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SequenceSample {
    /// Active skeletal clip: `(actor_id, weighted clip-local seconds)`.
    pub skeleton: Option<(u64, f32)>,
    /// Multi-clip pose blend (up to four overlapping skeleton clips) when the
    /// dominant skeletal actor has overlapping skeleton clips at the playhead.
    pub skeleton_blend: Option<SampledSkeletonBlend>,
    /// Active actor transforms.
    pub transforms: Vec<SampledTransform>,
    /// Active camera pose.
    pub camera: Option<ViewportCamera>,
}

/// Non-linear animation sequence edited in the host animation panel.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct AnimationSequence {
    /// Frame rate used for grid ticks / frame stepping.
    pub fps: u32,
    /// Total timeline duration in seconds.
    pub duration_s: f32,
    /// Playhead position in seconds.
    pub playhead_s: f32,
    /// Playback running (always reset to `false` when loaded).
    pub playing: bool,
    /// Loop at the end.
    pub looped: bool,
    /// Playback speed multiplier (`0.25..=4.0`).
    pub speed: f32,
    /// Selected clip id.
    #[serde(default)]
    pub selected_clip: Option<u64>,
    /// Tracks in display order.
    pub tracks: Vec<SequenceTrack>,
    #[serde(skip)]
    next_id: u64,
    #[serde(skip)]
    dirty: bool,
}

#[derive(Serialize, Deserialize)]
struct SequenceFile {
    schema: String,
    sequence: AnimationSequence,
}

impl AnimationSequence {
    /// Empty sequence of default duration 8 seconds with loop on.
    pub fn empty(duration_s: f32) -> Self {
        Self {
            fps: 30,
            duration_s: duration_s.max(1.0),
            playhead_s: 0.0,
            playing: false,
            looped: true,
            speed: 1.0,
            selected_clip: None,
            tracks: Vec::new(),
            next_id: 1,
            dirty: false,
        }
    }

    /// Builds the default demo sequence for the hero actor: repeated skeletal
    /// clips (trimmed to 1.8 s of a 2.0 s cycle), a transform clip with five
    /// keyframes and an 8 s camera orbit clip with five keyframes.
    pub fn new_default(
        hero_id: u64,
        base_position: [f32; 3],
        base_yaw: f32,
        base_scale: f32,
        skeleton: Option<(&str, f32)>,
    ) -> Self {
        let mut sequence = Self::empty(8.0);
        if let Some((clip_name, source_duration)) = skeleton {
            let mut clips = Vec::new();
            for (index, start) in [0.0_f32, 2.2, 4.4].into_iter().enumerate() {
                let id = sequence.alloc_id();
                clips.push(SequenceClip {
                    id,
                    name: format!("{} · {}", clip_name, index + 1),
                    start_s: start,
                    duration_s: 1.8,
                    fade_curve: FadeCurve::Linear,
                    kind: ClipKind::Skeleton {
                        actor_id: hero_id,
                        clip_name: clip_name.to_owned(),
                        source_duration_s: source_duration.max(0.2),
                        source_in_s: 0.0,
                    },
                });
            }
            if let Some(first) = clips.first() {
                sequence.selected_clip = Some(first.id);
            }
            let skeleton_track_id = sequence.alloc_id();
            sequence.tracks.push(SequenceTrack {
                id: skeleton_track_id,
                name: format!("角色骨骼 · {clip_name}"),
                kind: TrackKind::Skeleton,
                actor_id: Some(hero_id),
                clips,
            });
        }
        let transform_clip_id = sequence.alloc_id();
        let transform_track_id = sequence.alloc_id();
        sequence.tracks.push(SequenceTrack {
            id: transform_track_id,
            name: "主角变换 · Transform".to_owned(),
            kind: TrackKind::Transform,
            actor_id: Some(hero_id),
            clips: vec![SequenceClip {
                id: transform_clip_id,
                name: "主角移动/弹跳".to_owned(),
                start_s: 0.4,
                duration_s: 5.2,
                fade_curve: FadeCurve::Linear,
                kind: ClipKind::Transform {
                    actor_id: hero_id,
                    keys: vec![
                        TransformKey {
                            time_s: 0.0,
                            position_mm: base_position,
                            yaw_deg: base_yaw,
                            scale: base_scale,
                            ..Default::default()
                        },
                        TransformKey {
                            time_s: 1.3,
                            position_mm: [0.0, 1880.0, base_position[2]],
                            yaw_deg: 6.0,
                            scale: base_scale * 1.12,
                            ..Default::default()
                        },
                        TransformKey {
                            time_s: 2.6,
                            position_mm: [620.0, 1600.0, base_position[2] + 260.0],
                            yaw_deg: 42.0,
                            scale: base_scale,
                            ..Default::default()
                        },
                        TransformKey {
                            time_s: 3.9,
                            position_mm: [-520.0, 1720.0, base_position[2] - 120.0],
                            yaw_deg: -32.0,
                            scale: base_scale * 0.94,
                            ..Default::default()
                        },
                        TransformKey {
                            time_s: 5.2,
                            position_mm: base_position,
                            yaw_deg: base_yaw,
                            scale: base_scale,
                            ..Default::default()
                        },
                    ],
                },
            }],
        });
        let camera_clip_id = sequence.alloc_id();
        let camera_track_id = sequence.alloc_id();
        let base_camera = ViewportCamera {
            target_mm: base_position,
            yaw_deg: 0.0,
            pitch_deg: 0.0,
            distance_mm: 5200.0,
        };
        sequence.tracks.push(SequenceTrack {
            id: camera_track_id,
            name: "镜头环绕 · Camera".to_owned(),
            kind: TrackKind::Camera,
            actor_id: Some(hero_id),
            clips: vec![SequenceClip {
                id: camera_clip_id,
                name: "环绕镜头 Orbit".to_owned(),
                start_s: 0.0,
                duration_s: 8.0,
                fade_curve: FadeCurve::Linear,
                kind: ClipKind::Camera {
                    keys: vec![
                        CameraKey {
                            time_s: 0.0,
                            camera: base_camera,
                            ..Default::default()
                        },
                        CameraKey {
                            time_s: 2.4,
                            camera: ViewportCamera {
                                target_mm: base_position,
                                yaw_deg: 34.0,
                                pitch_deg: -12.0,
                                distance_mm: 5700.0,
                            },
                            ..Default::default()
                        },
                        CameraKey {
                            time_s: 4.8,
                            camera: ViewportCamera {
                                target_mm: base_position,
                                yaw_deg: -26.0,
                                pitch_deg: -7.0,
                                distance_mm: 4700.0,
                            },
                            ..Default::default()
                        },
                        CameraKey {
                            time_s: 6.4,
                            camera: ViewportCamera {
                                target_mm: base_position,
                                yaw_deg: 14.0,
                                pitch_deg: -9.0,
                                distance_mm: 5400.0,
                            },
                            ..Default::default()
                        },
                        CameraKey {
                            time_s: 8.0,
                            camera: base_camera,
                            ..Default::default()
                        },
                    ],
                },
            }],
        });
        sequence.dirty = true;
        sequence
    }

    fn alloc_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        id
    }

    /// Whether editing/playback changed the sampled pose since the last check.
    pub fn take_dirty(&mut self) -> bool {
        std::mem::take(&mut self.dirty)
    }

    /// Marks the sequence dirty (used by UI drags that mutate clip fields).
    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }
    /// Serializes the sequence as a pretty-printed `trit-animation 1` JSON
    /// document (the on-disk `*.motion.json` contract).
    pub fn to_json(&self) -> Result<String, String> {
        let mut sequence = self.clone();
        sequence.playing = false;
        let file = SequenceFile {
            schema: ANIMATION_SCHEMA.to_owned(),
            sequence,
        };
        serde_json::to_string_pretty(&file).map_err(|error| error.to_string())
    }

    /// Parses and strictly validates a `trit-animation 1` JSON document.
    pub fn from_json(json: &str) -> Result<Self, String> {
        let file: SequenceFile =
            serde_json::from_str(json).map_err(|error| format!("JSON 解析失败: {error}"))?;
        if file.schema != ANIMATION_SCHEMA {
            return Err(format!(
                "不支持的时间线 schema: {}（需要 {}）",
                file.schema, ANIMATION_SCHEMA
            ));
        }
        let mut sequence = file.sequence;
        sequence.validate_and_normalize()?;
        Ok(sequence)
    }

    fn validate_and_normalize(&mut self) -> Result<(), String> {
        if self.fps == 0 || self.fps > 120 {
            return Err(format!("fps 越界: {}", self.fps));
        }
        if !self.duration_s.is_finite() || !(1.0..=600.0).contains(&self.duration_s) {
            return Err(format!("时长越界: {}", self.duration_s));
        }
        if !self.speed.is_finite() || !(0.25..=4.0).contains(&self.speed) {
            return Err(format!("播放倍率越界: {}", self.speed));
        }
        if !self.playhead_s.is_finite() {
            return Err("播放头非有限".to_owned());
        }
        self.playhead_s = self.playhead_s.clamp(0.0, self.duration_s);
        self.playing = false;
        if self.tracks.len() > 8 {
            return Err("轨道数超过上限 8".to_owned());
        }
        let mut ids = std::collections::BTreeSet::new();
        let mut max_id = 0u64;
        for (track_index, track) in self.tracks.iter_mut().enumerate() {
            if track.id == 0 || !ids.insert(track.id) {
                return Err(format!("轨道 {track_index} id 重复或为 0"));
            }
            max_id = max_id.max(track.id);
            if track.clips.len() > 32 {
                return Err(format!("轨道 {track_index} 剪辑数超过上限 32"));
            }
            track.clips.sort_by(|a, b| a.start_s.total_cmp(&b.start_s));
            for clip in &track.clips {
                if clip.id == 0 || !ids.insert(clip.id) {
                    return Err(format!("剪辑 id 重复或为 0（轨道 {track_index}）"));
                }
                max_id = max_id.max(clip.id);
                if !clip.start_s.is_finite()
                    || !clip.duration_s.is_finite()
                    || clip.start_s < -1.0e-4
                    || clip.duration_s <= 0.0
                {
                    return Err(format!("剪辑 {} 起点/时长非法", clip.id));
                }
                if clip.end_s() > self.duration_s + 1.0e-3 {
                    return Err(format!(
                        "剪辑 {} 超出时间线时长 ({:.2} > {:.2})",
                        clip.id,
                        clip.end_s(),
                        self.duration_s
                    ));
                }
                match (&track.kind, &clip.kind) {
                    (
                        TrackKind::Skeleton,
                        ClipKind::Skeleton {
                            actor_id,
                            source_duration_s,
                            source_in_s,
                            ..
                        },
                    ) => {
                        if *actor_id == 0
                            || !source_duration_s.is_finite()
                            || *source_duration_s <= 0.0
                            || !source_in_s.is_finite()
                            || *source_in_s < 0.0
                            || *source_in_s >= *source_duration_s
                        {
                            return Err(format!("骨骼剪辑 {} 参数非法", clip.id));
                        }
                    }
                    (TrackKind::Transform, ClipKind::Transform { actor_id, keys }) => {
                        if *actor_id == 0 {
                            return Err(format!("变换剪辑 {} actor_id 为 0", clip.id));
                        }
                        let mut last = -1.0_f32;
                        for key in keys {
                            if !key.time_s.is_finite()
                                || key.time_s < 0.0
                                || key.time_s > clip.duration_s + 1.0e-3
                                || key.time_s < last - 1.0e-4
                                || !key.position_mm.iter().all(|value| value.is_finite())
                                || !key.yaw_deg.is_finite()
                                || !key.scale.is_finite()
                                || key.scale <= 0.0
                                || !handles_finite(&key.handles)
                            {
                                return Err(format!("变换剪辑 {} 关键帧非法或未排序", clip.id));
                            }
                            last = key.time_s;
                        }
                    }
                    (TrackKind::Camera, ClipKind::Camera { keys }) => {
                        let mut last = -1.0_f32;
                        for key in keys {
                            let camera = key.camera;
                            if !key.time_s.is_finite()
                                || key.time_s < 0.0
                                || key.time_s > clip.duration_s + 1.0e-3
                                || key.time_s < last - 1.0e-4
                                || !camera.target_mm.iter().all(|value| value.is_finite())
                                || !camera.yaw_deg.is_finite()
                                || !camera.pitch_deg.is_finite()
                                || !camera.distance_mm.is_finite()
                                || camera.distance_mm <= 0.0
                                || !handles_finite(&key.handles)
                            {
                                return Err(format!("镜头剪辑 {} 关键帧非法或未排序", clip.id));
                            }
                            last = key.time_s;
                        }
                    }
                    (
                        TrackKind::Audio,
                        ClipKind::Audio {
                            clip_name,
                            source_duration_s,
                            source_in_s,
                        },
                    ) => {
                        if clip_name.is_empty()
                            || clip_name.len() > 64
                            || !source_duration_s.is_finite()
                            || *source_duration_s <= 0.0
                            || !source_in_s.is_finite()
                            || *source_in_s < 0.0
                            || *source_in_s >= *source_duration_s
                        {
                            return Err(format!("音频剪辑 {} 参数非法", clip.id));
                        }
                    }
                    (
                        TrackKind::Video,
                        ClipKind::Video {
                            clip_name,
                            source_duration_s,
                            source_in_s,
                        },
                    ) => {
                        if clip_name.is_empty()
                            || clip_name.len() > 64
                            || !source_duration_s.is_finite()
                            || *source_duration_s <= 0.0
                            || !source_in_s.is_finite()
                            || *source_in_s < 0.0
                            || *source_in_s >= *source_duration_s
                        {
                            return Err(format!("视频剪辑 {} 参数非法", clip.id));
                        }
                    }
                    _ => {
                        return Err(format!(
                            "轨道 {track_index} 类型与剪辑 {} 类型不匹配",
                            clip.id
                        ));
                    }
                }
            }
        }
        if let Some(selected) = self.selected_clip
            && !ids.contains(&selected)
        {
            self.selected_clip = None;
        }
        self.next_id = max_id.saturating_add(1).max(1);
        self.dirty = true;
        Ok(())
    }

    /// Advances the playhead when playing; returns whether it moved.
    pub fn advance(&mut self, dt_s: f32) -> bool {
        if !self.playing || !dt_s.is_finite() || dt_s <= 0.0 {
            return false;
        }
        let dt = dt_s.min(0.1) * self.speed;
        self.playhead_s += dt;
        if self.playhead_s >= self.duration_s {
            if self.looped {
                self.playhead_s = self.playhead_s.rem_euclid(self.duration_s);
            } else {
                self.playhead_s = self.duration_s;
                self.playing = false;
            }
        }
        self.dirty = true;
        true
    }

    /// Scrubs the playhead to `time_s` and pauses playback.
    pub fn seek(&mut self, time_s: f32) {
        if !time_s.is_finite() {
            return;
        }
        self.playhead_s = time_s.clamp(0.0, self.duration_s);
        self.playing = false;
        self.dirty = true;
    }

    /// Toggles playback; restarting from the end rewinds to zero.
    pub fn toggle_play(&mut self) {
        if self.playing {
            self.playing = false;
        } else {
            if self.playhead_s >= self.duration_s - 1.0e-4 {
                self.playhead_s = 0.0;
            }
            self.playing = true;
        }
        self.dirty = true;
    }

    /// Stops playback and rewinds to zero.
    pub fn stop(&mut self) {
        self.playing = false;
        self.playhead_s = 0.0;
        self.dirty = true;
    }

    /// Sets playback speed (clamped `0.25..=4.0`).
    pub fn set_speed(&mut self, speed: f32) {
        if speed.is_finite() {
            self.speed = speed.clamp(0.25, 4.0);
            self.dirty = true;
        }
    }

    /// Finds a clip's `(track_index, clip_index)`.
    pub fn find_clip(&self, clip_id: u64) -> Option<(usize, usize)> {
        for (track_index, track) in self.tracks.iter().enumerate() {
            if let Some(clip_index) = track.clips.iter().position(|clip| clip.id == clip_id) {
                return Some((track_index, clip_index));
            }
        }
        None
    }

    /// Selected clip, if any.
    pub fn selected_clip(&self) -> Option<&SequenceClip> {
        let clip_id = self.selected_clip?;
        let (track, clip) = self.find_clip(clip_id)?;
        self.tracks.get(track)?.clips.get(clip)
    }

    /// Selected track, if any.
    pub fn selected_track(&self) -> Option<&SequenceTrack> {
        let clip_id = self.selected_clip?;
        let (track, _) = self.find_clip(clip_id)?;
        self.tracks.get(track)
    }

    /// Selects a clip by id (`None` clears the selection).
    pub fn select_clip(&mut self, clip_id: Option<u64>) {
        self.selected_clip = clip_id.filter(|id| self.find_clip(*id).is_some());
        self.dirty = true;
    }

    /// Moves a clip to `new_start_s` (0.05 s snapping, clamped to the
    /// timeline) keeping its clips ordered.
    pub fn move_clip(&mut self, clip_id: u64, new_start_s: f32) {
        let Some((track_index, clip_index)) = self.find_clip(clip_id) else {
            return;
        };
        let duration_s = self.duration_s;
        let Some(clip) = self
            .tracks
            .get_mut(track_index)
            .and_then(|track| track.clips.get_mut(clip_index))
        else {
            return;
        };
        let snapped = (new_start_s * 20.0).round() / 20.0;
        clip.start_s = snapped.clamp(0.0, (duration_s - clip.duration_s).max(0.0));
        if let Some(track) = self.tracks.get_mut(track_index) {
            track.clips.sort_by(|a, b| a.start_s.total_cmp(&b.start_s));
        }
        self.dirty = true;
    }

    /// Trims the clip's right edge to `new_end_s` (minimum duration 0.2 s;
    /// skeletal clips cannot exceed their source clip length). Transform and
    /// camera keyframes beyond the new end are dropped and a boundary key is
    /// kept at the new end so the clip stays valid JSON and continuous.
    pub fn trim_clip_end(&mut self, clip_id: u64, new_end_s: f32) {
        let Some(clip) = self
            .find_clip(clip_id)
            .and_then(|(track, clip)| self.tracks.get_mut(track)?.clips.get_mut(clip))
        else {
            return;
        };
        let max_duration = clip_max_duration(clip, self.duration_s);
        let duration = (new_end_s - clip.start_s).clamp(0.2, max_duration);
        if (duration - clip.duration_s).abs() < 1.0e-6 {
            return;
        }
        clip.duration_s = duration;
        trim_clip_keys_right(clip);
        self.dirty = true;
    }

    /// Ripple trim: moves the clip's right edge to `new_end_s` and shifts every
    /// later clip on the same track by the applied duration delta, keeping the
    /// gaps between following clips. Positive growth is clamped so the last
    /// following clip stays inside the timeline; returns the applied delta.
    pub fn ripple_trim_clip_end(&mut self, clip_id: u64, new_end_s: f32) -> f32 {
        let Some((track_index, clip_index)) = self.find_clip(clip_id) else {
            return 0.0;
        };
        let timeline_duration = self.duration_s;
        let Some(track) = self.tracks.get_mut(track_index) else {
            return 0.0;
        };
        let Some(clip) = track.clips.get(clip_index) else {
            return 0.0;
        };
        let current_duration = clip.duration_s;
        let max_duration = clip_max_duration(clip, timeline_duration);
        let desired = (new_end_s - clip.start_s).clamp(0.2, max_duration);
        let mut delta = desired - current_duration;
        let follower_ends = track.clips[clip_index + 1..]
            .iter()
            .map(|clip| clip.end_s())
            .fold(f32::NEG_INFINITY, f32::max);
        let follower_starts = track.clips[clip_index + 1..]
            .iter()
            .map(|clip| clip.start_s)
            .fold(f32::INFINITY, f32::min);
        if follower_ends.is_finite() {
            if delta > 0.0 {
                delta = delta.min((timeline_duration - follower_ends).max(0.0));
            } else if delta < 0.0 {
                delta = delta.max((-follower_starts).min(0.0));
            }
        }
        let new_duration = (current_duration + delta).clamp(0.2, max_duration);
        let applied = new_duration - current_duration;
        if applied.abs() < 1.0e-6 {
            return 0.0;
        }
        if let Some(clip) = track.clips.get_mut(clip_index) {
            clip.duration_s = new_duration;
            trim_clip_keys_right(clip);
        }
        for follower in &mut track.clips[clip_index + 1..] {
            follower.start_s = (follower.start_s + applied).max(0.0);
        }
        self.dirty = true;
        applied
    }

    /// Roll edit: moves the shared cut between two abutting clips on the same
    /// track by `delta_s` relative to their current cut (`left.end ==
    /// right.start`). The left clip's out point and the right clip's in point
    /// move together, and the right clip keeps its source content aligned in
    /// timeline time (skeleton source offset wraps; keyframe clips drop keys
    /// before the new in point and get a boundary key at 0). Returns the
    /// clamped delta actually applied.
    pub fn roll_cut(&mut self, left_id: u64, right_id: u64, delta_s: f32) -> f32 {
        if !delta_s.is_finite() {
            return 0.0;
        }
        let Some((left_track, left_index)) = self.find_clip(left_id) else {
            return 0.0;
        };
        let Some((right_track, right_index)) = self.find_clip(right_id) else {
            return 0.0;
        };
        if left_track != right_track || right_index != left_index + 1 {
            return 0.0;
        }
        let timeline_duration = self.duration_s;
        let Some(track) = self.tracks.get(left_track) else {
            return 0.0;
        };
        let Some(left) = track.clips.get(left_index) else {
            return 0.0;
        };
        let Some(right) = track.clips.get(right_index) else {
            return 0.0;
        };
        if (right.start_s - left.end_s()).abs() > 0.02 {
            return 0.0;
        }
        let cut = right.start_s;
        let left_max = clip_max_duration(left, timeline_duration);
        let left_duration = left.duration_s;
        let right_duration = right.duration_s;
        let lower = 0.2 - left_duration;
        let upper = ((left_max - left_duration).min(right_duration - 0.2)).max(lower);
        let delta = delta_s.clamp(lower, upper);
        if delta.abs() < 1.0e-6 {
            return 0.0;
        }
        let new_left_duration = (left_duration + delta).clamp(0.2, left_max);
        let new_right_start = (cut + delta).max(0.0);
        let new_right_duration = (right_duration - delta).clamp(0.2, timeline_duration);
        let Some(track) = self.tracks.get_mut(left_track) else {
            return 0.0;
        };
        if let Some(left) = track.clips.get_mut(left_index) {
            left.duration_s = new_left_duration;
            trim_clip_keys_right(left);
        }
        if let Some(right) = track.clips.get_mut(right_index) {
            right.start_s = new_right_start;
            right.duration_s = new_right_duration;
            match &mut right.kind {
                ClipKind::Skeleton {
                    source_duration_s,
                    source_in_s,
                    ..
                }
                | ClipKind::Audio {
                    source_duration_s,
                    source_in_s,
                    ..
                }
                | ClipKind::Video {
                    source_duration_s,
                    source_in_s,
                    ..
                } => {
                    let source_duration = (*source_duration_s).max(0.2);
                    *source_in_s = (*source_in_s + delta).rem_euclid(source_duration);
                }
                ClipKind::Transform { keys, .. } => {
                    *keys = trim_transform_keys_left(keys, delta, new_right_duration);
                }
                ClipKind::Camera { keys } => {
                    *keys = trim_camera_keys_left(keys, delta, new_right_duration);
                }
            }
        }
        self.dirty = true;
        delta
    }

    /// Slip edit: shifts the clip's source content while keeping its timeline
    /// start and duration. Skeleton clips wrap `source_in_s` around their
    /// source cycle (positive `delta_s` moves content later, sampling earlier
    /// source); transform/camera clips shift keyframes right within any
    /// headroom up to the clip duration and hold the first key at time 0.
    /// Returns the applied shift in seconds (skeleton: the requested delta
    /// wrapped to the nearest equivalent; keyframes: clamped delta).
    pub fn slip_clip(&mut self, clip_id: u64, delta_s: f32) -> f32 {
        if !delta_s.is_finite() {
            return 0.0;
        }
        let Some((track_index, clip_index)) = self.find_clip(clip_id) else {
            return 0.0;
        };
        let Some(clip) = self
            .tracks
            .get_mut(track_index)
            .and_then(|track| track.clips.get_mut(clip_index))
        else {
            return 0.0;
        };
        let applied = match &mut clip.kind {
            ClipKind::Skeleton {
                source_duration_s,
                source_in_s,
                ..
            }
            | ClipKind::Audio {
                source_duration_s,
                source_in_s,
                ..
            }
            | ClipKind::Video {
                source_duration_s,
                source_in_s,
                ..
            } => {
                let source_duration = (*source_duration_s).max(0.2);
                *source_in_s = (*source_in_s - delta_s).rem_euclid(source_duration);
                delta_s
            }
            ClipKind::Transform { keys, .. } => {
                let Some(first) = keys.first() else {
                    return 0.0;
                };
                let last_time = keys.iter().map(|key| key.time_s).fold(0.0_f32, f32::max);
                let max_shift = (clip.duration_s - last_time).max(0.0);
                let shift = delta_s.clamp(0.0, max_shift);
                if shift <= 1.0e-6 {
                    return 0.0;
                }
                let mut out = Vec::with_capacity(keys.len() + 1);
                let mut head = first.clone();
                head.time_s = 0.0;
                out.push(head);
                for key in keys.iter() {
                    let mut shifted = key.clone();
                    shifted.time_s = (key.time_s + shift).min(clip.duration_s);
                    out.push(shifted);
                }
                out.sort_by(|a, b| a.time_s.total_cmp(&b.time_s));
                *keys = out;
                shift
            }
            ClipKind::Camera { keys } => {
                let Some(first) = keys.first() else {
                    return 0.0;
                };
                let last_time = keys.iter().map(|key| key.time_s).fold(0.0_f32, f32::max);
                let max_shift = (clip.duration_s - last_time).max(0.0);
                let shift = delta_s.clamp(0.0, max_shift);
                if shift <= 1.0e-6 {
                    return 0.0;
                }
                let mut out = Vec::with_capacity(keys.len() + 1);
                let mut head = first.clone();
                head.time_s = 0.0;
                out.push(head);
                for key in keys.iter() {
                    let mut shifted = key.clone();
                    shifted.time_s = (key.time_s + shift).min(clip.duration_s);
                    out.push(shifted);
                }
                out.sort_by(|a, b| a.time_s.total_cmp(&b.time_s));
                *keys = out;
                shift
            }
        };
        if applied.abs() > 1.0e-6 {
            self.dirty = true;
        }
        applied
    }

    /// Current slip offset of a skeleton/audio clip's source cycle in seconds.
    pub fn clip_source_in(&self, clip_id: u64) -> Option<f32> {
        let (track_index, clip_index) = self.find_clip(clip_id)?;
        let clip = self.tracks.get(track_index)?.clips.get(clip_index)?;
        match &clip.kind {
            ClipKind::Skeleton { source_in_s, .. }
            | ClipKind::Audio { source_in_s, .. }
            | ClipKind::Video { source_in_s, .. } => Some(*source_in_s),
            ClipKind::Transform { .. } | ClipKind::Camera { .. } => None,
        }
    }

    /// Adds an audio waveform clip (`clip_name` references a built-in synth
    /// clip such as `sentinel_hum`) on the audio track, creating that track on
    /// first use. Returns the new clip id, or `None` for invalid input.
    pub fn add_audio_clip(
        &mut self,
        clip_name: &str,
        source_duration_s: f32,
        start_s: f32,
    ) -> Option<u64> {
        if clip_name.is_empty()
            || clip_name.len() > 64
            || !source_duration_s.is_finite()
            || source_duration_s <= 0.0
        {
            return None;
        }
        let source_duration = source_duration_s.max(0.2).min(self.duration_s);
        let duration = source_duration;
        let max_start = (self.duration_s - duration).max(0.0);
        let raw_start = if start_s.is_finite() {
            start_s.clamp(0.0, max_start)
        } else {
            0.0
        };
        let start_s = ((raw_start * 20.0).round() / 20.0).clamp(0.0, max_start);
        let track_index = match self
            .tracks
            .iter()
            .position(|track| track.kind == TrackKind::Audio)
        {
            Some(index) => index,
            None => {
                if self.tracks.len() >= 8 {
                    return None;
                }
                let track_id = self.alloc_id();
                self.tracks.push(SequenceTrack {
                    id: track_id,
                    name: "音频波形 · Audio".to_owned(),
                    kind: TrackKind::Audio,
                    actor_id: None,
                    clips: Vec::new(),
                });
                self.tracks.len() - 1
            }
        };
        let clip_id = self.alloc_id();
        if let Some(track) = self.tracks.get_mut(track_index) {
            track.clips.push(SequenceClip {
                id: clip_id,
                name: clip_name.to_owned(),
                start_s,
                duration_s: duration,
                fade_curve: FadeCurve::Linear,
                kind: ClipKind::Audio {
                    clip_name: clip_name.to_owned(),
                    source_duration_s: source_duration,
                    source_in_s: 0.0,
                },
            });
            track.clips.sort_by(|a, b| a.start_s.total_cmp(&b.start_s));
        }
        self.selected_clip = Some(clip_id);
        self.dirty = true;
        Some(clip_id)
    }

    /// Adds a video clip (`clip_name` references a decoded library video such
    /// as `sentinel_scan`) on the video track, creating that track on first
    /// use. Returns the new clip id, or `None` for invalid input or when no
    /// new track slot is available.
    pub fn add_video_clip(
        &mut self,
        clip_name: &str,
        source_duration_s: f32,
        start_s: f32,
    ) -> Option<u64> {
        if clip_name.is_empty()
            || clip_name.len() > 64
            || !source_duration_s.is_finite()
            || source_duration_s <= 0.0
        {
            return None;
        }
        let source_duration = source_duration_s.max(0.2).min(self.duration_s);
        let duration = source_duration;
        let max_start = (self.duration_s - duration).max(0.0);
        let raw_start = if start_s.is_finite() {
            start_s.clamp(0.0, max_start)
        } else {
            0.0
        };
        let start_s = ((raw_start * 20.0).round() / 20.0).clamp(0.0, max_start);
        let track_index = match self
            .tracks
            .iter()
            .position(|track| track.kind == TrackKind::Video)
        {
            Some(index) => index,
            None => {
                if self.tracks.len() >= 8 {
                    return None;
                }
                let track_id = self.alloc_id();
                self.tracks.push(SequenceTrack {
                    id: track_id,
                    name: "视频 · Video".to_owned(),
                    kind: TrackKind::Video,
                    actor_id: None,
                    clips: Vec::new(),
                });
                self.tracks.len() - 1
            }
        };
        let clip_id = self.alloc_id();
        if let Some(track) = self.tracks.get_mut(track_index) {
            track.clips.push(SequenceClip {
                id: clip_id,
                name: clip_name.to_owned(),
                start_s,
                duration_s: duration,
                fade_curve: FadeCurve::Linear,
                kind: ClipKind::Video {
                    clip_name: clip_name.to_owned(),
                    source_duration_s: source_duration,
                    source_in_s: 0.0,
                },
            });
            track.clips.sort_by(|a, b| a.start_s.total_cmp(&b.start_s));
        }
        self.selected_clip = Some(clip_id);
        self.dirty = true;
        Some(clip_id)
    }

    /// Ripple trim across every track: moves the clip's right edge to
    /// `new_end_s` and shifts later clips on all tracks by the applied delta
    /// (clips after the edited clip on its own track, and clips starting at or
    /// after the clip's original end on other tracks), keeping cross-track
    /// sync and clamping growth so no follower leaves the timeline. Returns
    /// the applied delta in seconds.
    pub fn ripple_trim_clip_all_tracks(&mut self, clip_id: u64, new_end_s: f32) -> f32 {
        let Some((track_index, clip_index)) = self.find_clip(clip_id) else {
            return 0.0;
        };
        let timeline_duration = self.duration_s;
        let Some(track) = self.tracks.get(track_index) else {
            return 0.0;
        };
        let Some(clip) = track.clips.get(clip_index) else {
            return 0.0;
        };
        let start_s = clip.start_s;
        let old_end_s = clip.end_s();
        let current_duration = clip.duration_s;
        let max_duration = clip_max_duration(clip, timeline_duration);
        let desired = (new_end_s - start_s).clamp(0.2, max_duration);
        let mut delta = desired - current_duration;
        let mut follower_end = f32::NEG_INFINITY;
        let mut follower_start = f32::INFINITY;
        let is_follower = |track_idx: usize, clip_idx: usize, candidate: &SequenceClip| -> bool {
            if track_idx == track_index {
                clip_idx > clip_index
            } else {
                candidate.start_s >= old_end_s - 1.0e-4
            }
        };
        for (ti, other_track) in self.tracks.iter().enumerate() {
            for (ci, candidate) in other_track.clips.iter().enumerate() {
                if is_follower(ti, ci, candidate) {
                    follower_end = follower_end.max(candidate.end_s());
                    follower_start = follower_start.min(candidate.start_s);
                }
            }
        }
        if follower_end.is_finite() {
            if delta > 0.0 {
                delta = delta.min((timeline_duration - follower_end).max(0.0));
            } else if delta < 0.0 {
                delta = delta.max((-follower_start).min(0.0));
            }
        }
        let new_duration = (current_duration + delta).clamp(0.2, max_duration);
        let applied = new_duration - current_duration;
        if applied.abs() < 1.0e-6 {
            return 0.0;
        }
        if let Some(clip) = self
            .tracks
            .get_mut(track_index)
            .and_then(|t| t.clips.get_mut(clip_index))
        {
            clip.duration_s = new_duration;
            trim_clip_keys_right(clip);
        }
        for (ti, other_track) in self.tracks.iter_mut().enumerate() {
            for (ci, candidate) in other_track.clips.iter_mut().enumerate() {
                if is_follower(ti, ci, candidate) {
                    candidate.start_s = (candidate.start_s + applied).max(0.0);
                }
            }
        }
        self.dirty = true;
        applied
    }

    /// Ripple delete: removes `clip_id` and closes the gap by shifting later
    /// clips left by the deleted clip's duration — later clips on the same
    /// track, and clips starting at or after the deleted clip's end on every
    /// other track. Returns whether the clip existed.
    pub fn ripple_delete_clip(&mut self, clip_id: u64) -> bool {
        let Some((track_index, clip_index)) = self.find_clip(clip_id) else {
            return false;
        };
        let Some(track) = self.tracks.get_mut(track_index) else {
            return false;
        };
        let Some(removed) = track.clips.get(clip_index).cloned() else {
            return false;
        };
        track.clips.remove(clip_index);
        let duration = removed.duration_s;
        let start_s = removed.start_s;
        let end_s = removed.end_s();
        for (ti, other_track) in self.tracks.iter_mut().enumerate() {
            for candidate in &mut other_track.clips {
                let follower = if ti == track_index {
                    candidate.start_s >= start_s - 1.0e-4
                } else {
                    candidate.start_s >= end_s - 1.0e-4
                };
                if follower {
                    candidate.start_s = (candidate.start_s - duration).max(0.0);
                }
            }
        }
        if self.selected_clip == Some(clip_id) {
            self.selected_clip = None;
        }
        self.dirty = true;
        true
    }

    /// Slide edit: moves `clip_id` by `delta_s` in time while left/right
    /// abutting neighbours absorb the move — the previous clip's right edge
    /// grows/shrinks by `delta_s` and the next clip's left edge moves with the
    /// clip (its timeline content stays anchored: skeleton/audio source offset
    /// wraps, keyframe clips re-base with a boundary key at 0). Requires both
    /// neighbours to exist and abut the clip (gap `<= 0.02s`). Returns the
    /// clamped delta applied.
    pub fn slide_clip(&mut self, clip_id: u64, delta_s: f32) -> f32 {
        if !delta_s.is_finite() {
            return 0.0;
        }
        let Some((track_index, clip_index)) = self.find_clip(clip_id) else {
            return 0.0;
        };
        if clip_index == 0 || clip_index + 1 >= self.tracks[track_index].clips.len() {
            return 0.0;
        }
        let timeline_duration = self.duration_s;
        let clips = &self.tracks[track_index].clips;
        let prev = clips[clip_index - 1].clone();
        let current = clips[clip_index].clone();
        let next = clips[clip_index + 1].clone();
        if (prev.end_s() - current.start_s).abs() > 0.02
            || (next.start_s - current.end_s()).abs() > 0.02
        {
            return 0.0;
        }
        let prev_max = clip_max_duration(&prev, timeline_duration);
        let next_max = clip_max_duration(&next, timeline_duration);
        let mut lower = 0.2 - prev.duration_s;
        let next_lower = match &next.kind {
            ClipKind::Skeleton { .. } | ClipKind::Audio { .. } | ClipKind::Video { .. } => {
                next.duration_s - next_max
            }
            _ => f32::NEG_INFINITY,
        };
        lower = lower.max(next_lower);
        let upper = ((prev_max - prev.duration_s).min(next.duration_s - 0.2)).max(lower);
        let delta = delta_s.clamp(lower, upper);
        if delta.abs() < 1.0e-6 {
            return 0.0;
        }
        let new_next_start = (next.start_s + delta).max(0.0);
        let new_next_duration = (next.duration_s - delta).max(0.2);
        let track = &mut self.tracks[track_index];
        if let Some(prev_clip) = track.clips.get_mut(clip_index - 1) {
            prev_clip.duration_s = (prev.duration_s + delta).clamp(0.2, prev_max);
            trim_clip_keys_right(prev_clip);
        }
        if let Some(current_clip) = track.clips.get_mut(clip_index) {
            current_clip.start_s = (current.start_s + delta).max(0.0);
        }
        if let Some(next_clip) = track.clips.get_mut(clip_index + 1) {
            next_clip.start_s = new_next_start;
            next_clip.duration_s = new_next_duration;
            match &mut next_clip.kind {
                ClipKind::Skeleton {
                    source_duration_s,
                    source_in_s,
                    ..
                }
                | ClipKind::Audio {
                    source_duration_s,
                    source_in_s,
                    ..
                }
                | ClipKind::Video {
                    source_duration_s,
                    source_in_s,
                    ..
                } => {
                    let source_duration = (*source_duration_s).max(0.2);
                    *source_in_s = (*source_in_s + delta).rem_euclid(source_duration);
                }
                ClipKind::Transform { keys, .. } => {
                    *keys = trim_transform_keys_left(keys, delta, new_next_duration);
                }
                ClipKind::Camera { keys } => {
                    *keys = trim_camera_keys_left(keys, delta, new_next_duration);
                }
            }
        }
        self.dirty = true;
        delta
    }

    /// Auto-clamped handle offset `(dt, dv)` for drawing derived handles of
    /// `AutoClamped` keys in the curve editor.
    pub fn auto_clamped_handle(
        &self,
        clip_id: u64,
        key_index: usize,
        channel: usize,
        is_out: bool,
    ) -> Option<(f32, f32)> {
        let (track_index, clip_index) = self.find_clip(clip_id)?;
        let clip = self.tracks.get(track_index)?.clips.get(clip_index)?;
        let times = clip.kind.key_times();
        if key_index >= times.len() {
            return None;
        }
        let values: Vec<f32> = (0..times.len())
            .map(|index| clip.kind.key_channel_value(index, channel))
            .collect::<Option<Vec<_>>>()?;
        auto_clamped_handle_delta(&times, &values, key_index, is_out)
    }

    /// Applies a [`CurveTemplate`] to the selected keyframes of the channel
    /// (or every keyframe when `key_indices` is empty). Interpolation is set
    /// per key; for `EaseOut`/`Bounce` the handles of `channel` are written
    /// segment by segment. Returns the number of keys targeted.
    pub fn apply_curve_template(
        &mut self,
        clip_id: u64,
        channel: usize,
        key_indices: &[usize],
        template: CurveTemplate,
    ) -> usize {
        let Some((track_index, clip_index)) = self.find_clip(clip_id) else {
            return 0;
        };
        let Some(clip) = self
            .tracks
            .get(track_index)
            .and_then(|track| track.clips.get(clip_index))
        else {
            return 0;
        };
        let (times, values, existing_handles): (Vec<f32>, Vec<f32>, Vec<[f32; 4]>) =
            match &clip.kind {
                ClipKind::Transform { keys, .. } if channel < 5 => (
                    keys.iter().map(|key| key.time_s).collect(),
                    keys.iter()
                        .map(|key| transform_channel_value(key, channel))
                        .collect(),
                    keys.iter().map(|key| key.handles[channel]).collect(),
                ),
                ClipKind::Camera { keys } if channel < 6 => (
                    keys.iter().map(|key| key.time_s).collect(),
                    keys.iter()
                        .map(|key| camera_channel_value(key, channel))
                        .collect(),
                    keys.iter().map(|key| key.handles[channel]).collect(),
                ),
                _ => return 0,
            };
        let count = times.len();
        if count == 0 {
            return 0;
        }
        let mut targets: Vec<usize> = if key_indices.is_empty() {
            (0..count).collect()
        } else {
            key_indices
                .iter()
                .copied()
                .filter(|index| *index < count)
                .collect()
        };
        targets.sort_unstable();
        targets.dedup();
        if targets.is_empty() {
            return 0;
        }
        let mut targeted = vec![false; count];
        for &index in &targets {
            targeted[index] = true;
        }
        let interp = match template {
            CurveTemplate::Linear => KeyInterp::Linear,
            CurveTemplate::Smooth => KeyInterp::Ease,
            CurveTemplate::EaseOut | CurveTemplate::Bounce => KeyInterp::Bezier,
            CurveTemplate::Stepped => KeyInterp::Stepped,
            CurveTemplate::AutoClamped => KeyInterp::AutoClamped,
        };
        let mut handles = existing_handles.clone();
        match template {
            CurveTemplate::Linear
            | CurveTemplate::Smooth
            | CurveTemplate::Stepped
            | CurveTemplate::AutoClamped => {
                for &index in &targets {
                    handles[index] = [0.0; 4];
                }
            }
            CurveTemplate::EaseOut | CurveTemplate::Bounce => {
                for &index in &targets {
                    if index + 1 >= count {
                        continue;
                    }
                    let span = times[index + 1] - times[index];
                    if span <= 1.0e-4 {
                        continue;
                    }
                    let dv = values[index + 1] - values[index];
                    let (out_dt, out_dv, in_dt, in_dv) = match template {
                        CurveTemplate::EaseOut => (span * 0.35, dv * 0.85, span * 0.35, 0.0),
                        CurveTemplate::Bounce => (span / 3.0, dv * 2.0, span / 3.0, dv * 0.5),
                        _ => unreachable!(),
                    };
                    handles[index][2] = out_dt;
                    handles[index][3] = out_dv;
                    handles[index + 1][0] = in_dt;
                    handles[index + 1][1] = in_dv;
                }
            }
        }
        let Some(clip) = self
            .tracks
            .get_mut(track_index)
            .and_then(|track| track.clips.get_mut(clip_index))
        else {
            return 0;
        };
        match &mut clip.kind {
            ClipKind::Transform { keys, .. } => {
                for (index, key) in keys.iter_mut().enumerate() {
                    if targeted[index] {
                        key.interp = interp;
                    }
                    key.handles[channel] = handles[index];
                }
            }
            ClipKind::Camera { keys } => {
                for (index, key) in keys.iter_mut().enumerate() {
                    if targeted[index] {
                        key.interp = interp;
                    }
                    key.handles[channel] = handles[index];
                }
            }
            _ => return 0,
        }
        self.dirty = true;
        targets.len()
    }

    /// Duplicates the selected clip immediately after itself.
    pub fn duplicate_selected_clip(&mut self) -> bool {
        let Some(selected) = self.selected_clip else {
            return false;
        };
        let Some((track_index, clip_index)) = self.find_clip(selected) else {
            return false;
        };
        let Some(source) = self
            .tracks
            .get(track_index)
            .and_then(|track| track.clips.get(clip_index))
            .cloned()
        else {
            return false;
        };
        let new_id = self.alloc_id();
        let mut copy = source;
        copy.id = new_id;
        copy.name = format!("{} 副本", copy.name);
        copy.start_s = (copy.start_s + copy.duration_s).min(self.duration_s - copy.duration_s);
        copy.start_s = copy.start_s.max(0.0);
        if let Some(track) = self.tracks.get_mut(track_index) {
            track.clips.push(copy);
            track.clips.sort_by(|a, b| a.start_s.total_cmp(&b.start_s));
        }
        self.selected_clip = Some(new_id);
        self.dirty = true;
        true
    }

    /// Deletes the selected clip.
    pub fn delete_selected_clip(&mut self) -> bool {
        let Some(selected) = self.selected_clip else {
            return false;
        };
        let Some((track_index, clip_index)) = self.find_clip(selected) else {
            return false;
        };
        if let Some(track) = self.tracks.get_mut(track_index) {
            track.clips.remove(clip_index);
        }
        self.selected_clip = None;
        self.dirty = true;
        true
    }

    /// Moves keyframe `key_index` of `clip_id` to `new_time_s`, clamped
    /// between its neighbours so keyframes stay ordered.
    pub fn move_keyframe(&mut self, clip_id: u64, key_index: usize, new_time_s: f32) -> bool {
        let Some((track_index, clip_index)) = self.find_clip(clip_id) else {
            return false;
        };
        let Some(clip) = self
            .tracks
            .get_mut(track_index)
            .and_then(|track| track.clips.get_mut(clip_index))
        else {
            return false;
        };
        let duration = clip.duration_s;
        let moved = match &mut clip.kind {
            ClipKind::Skeleton { .. } | ClipKind::Audio { .. } | ClipKind::Video { .. } => false,
            ClipKind::Transform { keys, .. } => {
                if key_index >= keys.len() {
                    false
                } else {
                    let low = if key_index == 0 {
                        0.0
                    } else {
                        keys[key_index - 1].time_s + 0.02
                    };
                    let high = if key_index + 1 >= keys.len() {
                        duration
                    } else {
                        keys[key_index + 1].time_s - 0.02
                    };
                    keys[key_index].time_s = new_time_s.clamp(low.min(high), high.max(low));
                    true
                }
            }
            ClipKind::Camera { keys } => {
                if key_index >= keys.len() {
                    false
                } else {
                    let low = if key_index == 0 {
                        0.0
                    } else {
                        keys[key_index - 1].time_s + 0.02
                    };
                    let high = if key_index + 1 >= keys.len() {
                        duration
                    } else {
                        keys[key_index + 1].time_s - 0.02
                    };
                    keys[key_index].time_s = new_time_s.clamp(low.min(high), high.max(high));
                    true
                }
            }
        };
        if moved {
            self.dirty = true;
        }
        moved
    }

    /// Interpolation mode of key `key_index` inside `clip_id`.
    pub fn key_interp(&self, clip_id: u64, key_index: usize) -> Option<KeyInterp> {
        let (track_index, clip_index) = self.find_clip(clip_id)?;
        let clip = self.tracks.get(track_index)?.clips.get(clip_index)?;
        match &clip.kind {
            ClipKind::Skeleton { .. } | ClipKind::Audio { .. } | ClipKind::Video { .. } => None,
            ClipKind::Transform { keys, .. } => keys.get(key_index).map(|key| key.interp),
            ClipKind::Camera { keys } => keys.get(key_index).map(|key| key.interp),
        }
    }

    /// Sets the interpolation mode of key `key_index` (transform/camera).
    pub fn set_key_interp(&mut self, clip_id: u64, key_index: usize, interp: KeyInterp) -> bool {
        let Some((track_index, clip_index)) = self.find_clip(clip_id) else {
            return false;
        };
        let Some(clip) = self
            .tracks
            .get_mut(track_index)
            .and_then(|track| track.clips.get_mut(clip_index))
        else {
            return false;
        };
        let changed = match &mut clip.kind {
            ClipKind::Skeleton { .. } | ClipKind::Audio { .. } | ClipKind::Video { .. } => false,
            ClipKind::Transform { keys, .. } => keys.get_mut(key_index).is_some_and(|key| {
                key.interp = interp;
                true
            }),
            ClipKind::Camera { keys } => keys.get_mut(key_index).is_some_and(|key| {
                key.interp = interp;
                true
            }),
        };
        if changed {
            self.dirty = true;
        }
        changed
    }

    /// Reads a key channel value (transform `[x,y,z,yaw,scale]`, camera
    /// `[target x,y,z,yaw,pitch,distance]`).
    pub fn key_channel_value(&self, clip_id: u64, key_index: usize, channel: usize) -> Option<f32> {
        let (track_index, clip_index) = self.find_clip(clip_id)?;
        let clip = self.tracks.get(track_index)?.clips.get(clip_index)?;
        clip.kind.key_channel_value(key_index, channel)
    }

    /// Writes a key channel value with per-channel legal clamping.
    pub fn set_key_channel_value(
        &mut self,
        clip_id: u64,
        key_index: usize,
        channel: usize,
        value: f32,
    ) -> bool {
        if !value.is_finite() {
            return false;
        }
        let Some((track_index, clip_index)) = self.find_clip(clip_id) else {
            return false;
        };
        let Some(clip) = self
            .tracks
            .get_mut(track_index)
            .and_then(|track| track.clips.get_mut(clip_index))
        else {
            return false;
        };
        let changed = match &mut clip.kind {
            ClipKind::Skeleton { .. } | ClipKind::Audio { .. } | ClipKind::Video { .. } => false,
            ClipKind::Transform { keys, .. } => {
                let Some(key) = keys.get_mut(key_index) else {
                    return false;
                };
                match channel {
                    0 => key.position_mm[0] = value,
                    1 => key.position_mm[1] = value,
                    2 => key.position_mm[2] = value,
                    3 => key.yaw_deg = value,
                    4 => key.scale = value.clamp(0.05, 16.0),
                    _ => return false,
                }
                true
            }
            ClipKind::Camera { keys } => {
                let Some(key) = keys.get_mut(key_index) else {
                    return false;
                };
                match channel {
                    0 => key.camera.target_mm[0] = value,
                    1 => key.camera.target_mm[1] = value,
                    2 => key.camera.target_mm[2] = value,
                    3 => key.camera.yaw_deg = value,
                    4 => key.camera.pitch_deg = value.clamp(-88.0, 88.0),
                    5 => key.camera.distance_mm = value.clamp(200.0, 30000.0),
                    _ => return false,
                }
                true
            }
        };
        if changed {
            self.dirty = true;
        }
        changed
    }

    /// Stored bezier handles `[in_t, in_v, out_t, out_v]` for a key channel.
    pub fn key_handle(&self, clip_id: u64, key_index: usize, channel: usize) -> Option<[f32; 4]> {
        let (track_index, clip_index) = self.find_clip(clip_id)?;
        let clip = self.tracks.get(track_index)?.clips.get(clip_index)?;
        match &clip.kind {
            ClipKind::Skeleton { .. } | ClipKind::Audio { .. } | ClipKind::Video { .. } => None,
            ClipKind::Transform { keys, .. } => keys
                .get(key_index)
                .and_then(|key| key.handles.get(channel).copied()),
            ClipKind::Camera { keys } => keys
                .get(key_index)
                .and_then(|key| key.handles.get(channel).copied()),
        }
    }

    /// Writes bezier handles for a key channel (non-finite values rejected,
    /// negative handle time clamped to zero).
    pub fn set_key_handle(
        &mut self,
        clip_id: u64,
        key_index: usize,
        channel: usize,
        handle: [f32; 4],
    ) -> bool {
        if !handle.iter().all(|value| value.is_finite()) {
            return false;
        }
        let clean = [handle[0].max(0.0), handle[1], handle[2].max(0.0), handle[3]];
        let Some((track_index, clip_index)) = self.find_clip(clip_id) else {
            return false;
        };
        let Some(clip) = self
            .tracks
            .get_mut(track_index)
            .and_then(|track| track.clips.get_mut(clip_index))
        else {
            return false;
        };
        let changed = match &mut clip.kind {
            ClipKind::Skeleton { .. } | ClipKind::Audio { .. } | ClipKind::Video { .. } => false,
            ClipKind::Transform { keys, .. } => keys
                .get_mut(key_index)
                .and_then(|key| key.handles.get_mut(channel))
                .is_some_and(|slot| {
                    *slot = clean;
                    true
                }),
            ClipKind::Camera { keys } => keys
                .get_mut(key_index)
                .and_then(|key| key.handles.get_mut(channel))
                .is_some_and(|slot| {
                    *slot = clean;
                    true
                }),
        };
        if changed {
            self.dirty = true;
        }
        changed
    }

    /// Samples one channel of a transform/camera clip at `local_t`.
    pub fn sample_clip_channel(&self, clip_id: u64, channel: usize, local_t: f32) -> Option<f32> {
        let (track_index, clip_index) = self.find_clip(clip_id)?;
        let clip = self.tracks.get(track_index)?.clips.get(clip_index)?;
        match &clip.kind {
            ClipKind::Skeleton { .. } | ClipKind::Audio { .. } | ClipKind::Video { .. } => None,
            ClipKind::Transform { keys, .. } => sample_transform_channel(keys, local_t, channel),
            ClipKind::Camera { keys } => sample_camera_channel(keys, local_t, channel),
        }
    }

    /// Local time of key `key_index` inside `clip_id`, if it exists.
    pub fn key_local_time(&self, clip_id: u64, key_index: usize) -> Option<f32> {
        let (track_index, clip_index) = self.find_clip(clip_id)?;
        let times = self
            .tracks
            .get(track_index)?
            .clips
            .get(clip_index)?
            .kind
            .key_times();
        times.get(key_index).copied()
    }

    /// Moves a set of keyframes rigidly by `delta_s` (clip-local seconds).
    /// `originals` holds `(clip_id, key_index, original_local_time_s)` captured
    /// when the drag began. The same delta is applied to every selected key
    /// across all clips; it is clamped so selected keys never cross unselected
    /// neighbours or leave their clip, and so relative offsets are preserved.
    /// Returns the delta actually applied.
    pub fn apply_keyframe_group_delta(
        &mut self,
        originals: &[(u64, usize, f32)],
        delta_s: f32,
    ) -> Option<f32> {
        if originals.is_empty() || !delta_s.is_finite() {
            return None;
        }
        let is_selected = |clip_id: u64, index: usize| {
            originals
                .iter()
                .any(|&(cid, idx, _)| cid == clip_id && idx == index)
        };
        let mut min_delta = f32::NEG_INFINITY;
        let mut max_delta = f32::INFINITY;
        for &(clip_id, key_index, original) in originals {
            if !original.is_finite() {
                return None;
            }
            let (track_index, clip_index) = self.find_clip(clip_id)?;
            let clip = self.tracks.get(track_index)?.clips.get(clip_index)?;
            let duration = clip.duration_s;
            let times = clip.kind.key_times();
            if key_index >= times.len() {
                return None;
            }
            let lower = if key_index == 0 || is_selected(clip_id, key_index - 1) {
                0.0
            } else {
                times[key_index - 1] + 0.02
            };
            let upper = if key_index + 1 >= times.len() || is_selected(clip_id, key_index + 1) {
                duration
            } else {
                times[key_index + 1] - 0.02
            };
            min_delta = min_delta.max(lower - original);
            max_delta = max_delta.min(upper - original);
        }
        if min_delta > max_delta {
            return None;
        }
        let clamped = delta_s.clamp(min_delta, max_delta);
        for &(clip_id, key_index, original) in originals {
            let (track_index, clip_index) = self.find_clip(clip_id)?;
            let clip = self
                .tracks
                .get_mut(track_index)?
                .clips
                .get_mut(clip_index)?;
            let duration = clip.duration_s;
            let new_time = (original + clamped).clamp(0.0, duration);
            match &mut clip.kind {
                ClipKind::Skeleton { .. } | ClipKind::Audio { .. } | ClipKind::Video { .. } => {
                    return None;
                }
                ClipKind::Transform { keys, .. } => {
                    keys.get_mut(key_index)?.time_s = new_time;
                }
                ClipKind::Camera { keys } => {
                    keys.get_mut(key_index)?.time_s = new_time;
                }
            }
        }
        self.dirty = true;
        Some(clamped)
    }

    /// Deletes every selected keyframe, keeping at least one key per clip.
    /// Returns how many keyframes were removed.
    pub fn delete_keyframes(&mut self, selection: &[(u64, usize)]) -> usize {
        let mut per_clip: std::collections::BTreeMap<u64, Vec<usize>> =
            std::collections::BTreeMap::new();
        for &(clip_id, key_index) in selection {
            per_clip.entry(clip_id).or_default().push(key_index);
        }
        let mut removed = 0usize;
        for (clip_id, mut indices) in per_clip {
            indices.sort_unstable();
            indices.dedup();
            let Some((track_index, clip_index)) = self.find_clip(clip_id) else {
                continue;
            };
            let Some(clip) = self
                .tracks
                .get_mut(track_index)
                .and_then(|track| track.clips.get_mut(clip_index))
            else {
                continue;
            };
            match &mut clip.kind {
                ClipKind::Skeleton { .. } | ClipKind::Audio { .. } | ClipKind::Video { .. } => {}
                ClipKind::Transform { keys, .. } => {
                    for index in indices.into_iter().rev() {
                        if keys.len() <= 1 {
                            break;
                        }
                        if index < keys.len() {
                            keys.remove(index);
                            removed += 1;
                        }
                    }
                }
                ClipKind::Camera { keys } => {
                    for index in indices.into_iter().rev() {
                        if keys.len() <= 1 {
                            break;
                        }
                        if index < keys.len() {
                            keys.remove(index);
                            removed += 1;
                        }
                    }
                }
            }
        }
        if removed > 0 {
            self.dirty = true;
        }
        removed
    }

    /// Inserts or updates (within 0.02 s) a transform keyframe inside
    /// `clip_id`, clamped to the clip's local duration.
    pub fn upsert_transform_key(&mut self, clip_id: u64, mut key: TransformKey) -> bool {
        let Some((track_index, clip_index)) = self.find_clip(clip_id) else {
            return false;
        };
        let Some(clip) = self
            .tracks
            .get(track_index)
            .and_then(|track| track.clips.get(clip_index))
        else {
            return false;
        };
        let duration = clip.duration_s;
        if !key.time_s.is_finite()
            || !key.position_mm.iter().all(|value| value.is_finite())
            || !key.yaw_deg.is_finite()
            || !key.scale.is_finite()
            || key.scale <= 0.0
        {
            return false;
        }
        key.time_s = key.time_s.clamp(0.0, duration);
        let ClipKind::Transform { keys, .. } =
            &mut self.tracks.get_mut(track_index).expect("track").clips[clip_index].kind
        else {
            return false;
        };
        if let Some(existing) = keys
            .iter_mut()
            .find(|existing| (existing.time_s - key.time_s).abs() < 0.02)
        {
            let time_s = existing.time_s;
            let interp = existing.interp;
            let handles = existing.handles;
            *existing = TransformKey {
                time_s,
                interp,
                handles,
                ..key
            };
        } else {
            keys.push(key);
            keys.sort_by(|a, b| a.time_s.total_cmp(&b.time_s));
        }
        self.dirty = true;
        true
    }

    /// Inserts or updates (within 0.02 s) a camera keyframe inside `clip_id`.
    pub fn upsert_camera_key(&mut self, clip_id: u64, mut key: CameraKey) -> bool {
        let Some((track_index, clip_index)) = self.find_clip(clip_id) else {
            return false;
        };
        let Some(clip) = self
            .tracks
            .get(track_index)
            .and_then(|track| track.clips.get(clip_index))
        else {
            return false;
        };
        let duration = clip.duration_s;
        let camera = key.camera;
        if !key.time_s.is_finite()
            || !camera.target_mm.iter().all(|value| value.is_finite())
            || !camera.yaw_deg.is_finite()
            || !camera.pitch_deg.is_finite()
            || !camera.distance_mm.is_finite()
            || camera.distance_mm <= 0.0
        {
            return false;
        }
        key.time_s = key.time_s.clamp(0.0, duration);
        let ClipKind::Camera { keys } =
            &mut self.tracks.get_mut(track_index).expect("track").clips[clip_index].kind
        else {
            return false;
        };
        if let Some(existing) = keys
            .iter_mut()
            .find(|existing| (existing.time_s - key.time_s).abs() < 0.02)
        {
            let time_s = existing.time_s;
            let interp = existing.interp;
            let handles = existing.handles;
            *existing = CameraKey {
                time_s,
                camera,
                interp,
                handles,
            };
        } else {
            keys.push(key);
            keys.sort_by(|a, b| a.time_s.total_cmp(&b.time_s));
        }
        self.dirty = true;
        true
    }

    /// Deletes keyframe `key_index` from a transform/camera clip (keeps at
    /// least one keyframe).
    pub fn delete_keyframe(&mut self, clip_id: u64, key_index: usize) -> bool {
        let Some((track_index, clip_index)) = self.find_clip(clip_id) else {
            return false;
        };
        let Some(clip) = self
            .tracks
            .get_mut(track_index)
            .and_then(|track| track.clips.get_mut(clip_index))
        else {
            return false;
        };
        let removed = match &mut clip.kind {
            ClipKind::Skeleton { .. } | ClipKind::Audio { .. } | ClipKind::Video { .. } => false,
            ClipKind::Transform { keys, .. } => {
                if key_index < keys.len() && keys.len() > 1 {
                    keys.remove(key_index);
                    true
                } else {
                    false
                }
            }
            ClipKind::Camera { keys } => {
                if key_index < keys.len() && keys.len() > 1 {
                    keys.remove(key_index);
                    true
                } else {
                    false
                }
            }
        };
        if removed {
            self.dirty = true;
        }
        removed
    }

    /// Splits the selected clip at the playhead (requires 0.1 s margin on both
    /// sides). Transform/camera clips get a boundary keyframe at the split so
    /// motion stays continuous; skeleton clips become two independent clips.
    /// The right half becomes selected. Returns `true` when a split happened.
    pub fn split_selected_clip_at_playhead(&mut self) -> bool {
        let Some(selected) = self.selected_clip else {
            return false;
        };
        let Some((track_index, clip_index)) = self.find_clip(selected) else {
            return false;
        };
        let Some(clip) = self
            .tracks
            .get(track_index)
            .and_then(|track| track.clips.get(clip_index))
            .cloned()
        else {
            return false;
        };
        let playhead = self.playhead_s;
        let local = playhead - clip.start_s;
        let right_duration = clip.duration_s - local;
        if local < 0.1 || right_duration < 0.1 {
            return false;
        }
        let new_id = self.alloc_id();
        let (left_kind, right_kind) = match &clip.kind {
            ClipKind::Skeleton {
                actor_id,
                clip_name,
                source_duration_s,
                source_in_s,
            } => {
                let source_duration = (*source_duration_s).max(0.2);
                let left_kind = ClipKind::Skeleton {
                    actor_id: *actor_id,
                    clip_name: clip_name.clone(),
                    source_duration_s: *source_duration_s,
                    source_in_s: *source_in_s,
                };
                let right_kind = ClipKind::Skeleton {
                    actor_id: *actor_id,
                    clip_name: clip_name.clone(),
                    source_duration_s: *source_duration_s,
                    source_in_s: (*source_in_s + local).rem_euclid(source_duration),
                };
                (left_kind, right_kind)
            }
            ClipKind::Audio {
                clip_name,
                source_duration_s,
                source_in_s,
            } => {
                let source_duration = (*source_duration_s).max(0.2);
                let left_kind = ClipKind::Audio {
                    clip_name: clip_name.clone(),
                    source_duration_s: *source_duration_s,
                    source_in_s: *source_in_s,
                };
                let right_kind = ClipKind::Audio {
                    clip_name: clip_name.clone(),
                    source_duration_s: *source_duration_s,
                    source_in_s: (*source_in_s + local).rem_euclid(source_duration),
                };
                (left_kind, right_kind)
            }
            ClipKind::Video {
                clip_name,
                source_duration_s,
                source_in_s,
            } => {
                let source_duration = (*source_duration_s).max(0.2);
                let left_kind = ClipKind::Video {
                    clip_name: clip_name.clone(),
                    source_duration_s: *source_duration_s,
                    source_in_s: *source_in_s,
                };
                let right_kind = ClipKind::Video {
                    clip_name: clip_name.clone(),
                    source_duration_s: *source_duration_s,
                    source_in_s: (*source_in_s + local).rem_euclid(source_duration),
                };
                (left_kind, right_kind)
            }
            ClipKind::Transform { actor_id, keys } => {
                let boundary = sample_transform(keys, local).unwrap_or_else(|| {
                    keys.last().cloned().unwrap_or(TransformKey {
                        time_s: 0.0,
                        position_mm: [0.0, 1600.0, -6800.0],
                        yaw_deg: 0.0,
                        scale: 1.0,
                        ..Default::default()
                    })
                });
                let mut left_keys: Vec<TransformKey> = keys
                    .iter()
                    .filter(|key| key.time_s < local - 1.0e-4)
                    .cloned()
                    .collect();
                left_keys.push(TransformKey {
                    time_s: local,
                    ..boundary.clone()
                });
                left_keys.sort_by(|a, b| a.time_s.total_cmp(&b.time_s));
                let mut right_keys: Vec<TransformKey> = keys
                    .iter()
                    .filter(|key| key.time_s > local + 1.0e-4)
                    .map(|key| TransformKey {
                        time_s: (key.time_s - local).max(0.0),
                        ..key.clone()
                    })
                    .collect();
                right_keys.push(TransformKey {
                    time_s: 0.0,
                    ..boundary
                });
                right_keys.sort_by(|a, b| a.time_s.total_cmp(&b.time_s));
                (
                    ClipKind::Transform {
                        actor_id: *actor_id,
                        keys: left_keys,
                    },
                    ClipKind::Transform {
                        actor_id: *actor_id,
                        keys: right_keys,
                    },
                )
            }
            ClipKind::Camera { keys } => {
                let boundary = sample_camera(keys, local)
                    .map(|camera| CameraKey {
                        time_s: local,
                        camera,
                        ..Default::default()
                    })
                    .unwrap_or_else(|| CameraKey {
                        time_s: local,
                        camera: ViewportCamera::default(),
                        ..Default::default()
                    });
                let mut left_keys: Vec<CameraKey> = keys
                    .iter()
                    .filter(|key| key.time_s < local - 1.0e-4)
                    .cloned()
                    .collect();
                left_keys.push(boundary.clone());
                left_keys.sort_by(|a, b| a.time_s.total_cmp(&b.time_s));
                let mut right_keys: Vec<CameraKey> = keys
                    .iter()
                    .filter(|key| key.time_s > local + 1.0e-4)
                    .map(|key| CameraKey {
                        time_s: (key.time_s - local).max(0.0),
                        camera: key.camera,
                        ..Default::default()
                    })
                    .collect();
                right_keys.push(CameraKey {
                    time_s: 0.0,
                    camera: boundary.camera,
                    ..Default::default()
                });
                right_keys.sort_by(|a, b| a.time_s.total_cmp(&b.time_s));
                (
                    ClipKind::Camera { keys: left_keys },
                    ClipKind::Camera { keys: right_keys },
                )
            }
        };
        let Some(track) = self.tracks.get_mut(track_index) else {
            return false;
        };
        if let Some(left) = track.clips.get_mut(clip_index) {
            left.duration_s = local;
            left.kind = left_kind;
        }
        track.clips.push(SequenceClip {
            id: new_id,
            name: format!("{} (2)", clip.name),
            start_s: playhead,
            duration_s: right_duration,
            fade_curve: clip.fade_curve,
            kind: right_kind,
        });
        track.clips.sort_by(|a, b| a.start_s.total_cmp(&b.start_s));
        self.selected_clip = Some(new_id);
        self.dirty = true;
        true
    }

    /// Adds skeletal + transform tracks for `actor_id` unless those tracks
    /// already exist. Returns true when at least one track was added.
    pub fn add_actor_track(
        &mut self,
        actor_id: u64,
        actor_name: &str,
        base_position: [f32; 3],
        base_yaw: f32,
        base_scale: f32,
        skeleton: Option<(&str, f32)>,
    ) -> bool {
        let mut added = false;
        let has_skeleton = self
            .tracks
            .iter()
            .any(|track| track.kind == TrackKind::Skeleton && track.actor_id == Some(actor_id));
        if let Some((clip_name, source_duration)) = skeleton
            && !has_skeleton
        {
            let clip_duration = source_duration.max(0.2).min(self.duration_s);
            let clip_id = self.alloc_id();
            let track_id = self.alloc_id();
            self.tracks.insert(
                0,
                SequenceTrack {
                    id: track_id,
                    name: format!("{actor_name} · {clip_name}"),
                    kind: TrackKind::Skeleton,
                    actor_id: Some(actor_id),
                    clips: vec![SequenceClip {
                        id: clip_id,
                        name: clip_name.to_owned(),
                        start_s: 0.0,
                        duration_s: clip_duration,
                        fade_curve: FadeCurve::Linear,
                        kind: ClipKind::Skeleton {
                            actor_id,
                            clip_name: clip_name.to_owned(),
                            source_duration_s: clip_duration.max(0.2),
                            source_in_s: 0.0,
                        },
                    }],
                },
            );
            self.selected_clip = Some(clip_id);
            added = true;
        }
        let has_transform = self
            .tracks
            .iter()
            .any(|track| track.kind == TrackKind::Transform && track.actor_id == Some(actor_id));
        if !has_transform {
            let duration = 2.4_f32.min(self.duration_s);
            let clip_id = self.alloc_id();
            let track_id = self.alloc_id();
            let start = (self.playhead_s).min(self.duration_s - duration).max(0.0);
            self.tracks.push(SequenceTrack {
                id: track_id,
                name: format!("{actor_name} · Transform"),
                kind: TrackKind::Transform,
                actor_id: Some(actor_id),
                clips: vec![SequenceClip {
                    id: clip_id,
                    name: format!("{actor_name} 变换"),
                    start_s: start,
                    duration_s: duration,
                    fade_curve: FadeCurve::Linear,
                    kind: ClipKind::Transform {
                        actor_id,
                        keys: vec![
                            TransformKey {
                                time_s: 0.0,
                                position_mm: base_position,
                                yaw_deg: base_yaw,
                                scale: base_scale,
                                ..Default::default()
                            },
                            TransformKey {
                                time_s: duration * 0.5,
                                position_mm: [
                                    base_position[0],
                                    base_position[1] + 220.0,
                                    base_position[2],
                                ],
                                yaw_deg: base_yaw + 35.0,
                                scale: base_scale,
                                ..Default::default()
                            },
                            TransformKey {
                                time_s: duration,
                                position_mm: base_position,
                                yaw_deg: base_yaw,
                                scale: base_scale,
                                ..Default::default()
                            },
                        ],
                    },
                }],
            });
            if self.selected_clip.is_none() {
                self.selected_clip = Some(clip_id);
            }
            added = true;
        }
        if added {
            self.dirty = true;
        }
        added
    }

    /// Samples skeletal, transform and camera clips at the playhead. Overlapping
    /// clips on one track crossfade with the incoming clip's [`FadeCurve`] and
    /// are blended per actor / camera (weights normalized). Skeletal overlaps
    /// pick the two highest-weight clips of the dominant actor as pose A/B
    /// (with their own clip-local clocks) and report them in
    /// [`SequenceSample::skeleton_blend`] for GPU pose blending.
    pub fn sample(&self) -> SequenceSample {
        let mut sample = SequenceSample::default();
        // actor id -> entries (clip id, weight, clip-local sample time)
        let mut skeleton_acc: Vec<(u64, Vec<SkeletonClipSample>)> = Vec::new();
        let mut transform_acc: Vec<(u64, f32, [f32; 3], f32, f32)> = Vec::new();
        let mut camera_acc: Option<(f32, [f32; 3], f32, f32, f32)> = None;
        for track in &self.tracks {
            for (clip_index, weight) in active_clip_weights(track, self.playhead_s) {
                if weight <= 1.0e-6 {
                    continue;
                }
                let clip = &track.clips[clip_index];
                let local = (self.playhead_s - clip.start_s).max(0.0);
                match &clip.kind {
                    ClipKind::Skeleton {
                        actor_id,
                        source_duration_s,
                        source_in_s,
                        ..
                    } => {
                        let time = if *source_duration_s > 0.0 {
                            (*source_in_s + local).rem_euclid(*source_duration_s)
                        } else {
                            0.0
                        };
                        if let Some((_, entries)) =
                            skeleton_acc.iter_mut().find(|(id, _)| id == actor_id)
                        {
                            entries.push((clip.id, weight, time));
                        } else {
                            skeleton_acc.push((*actor_id, vec![(clip.id, weight, time)]));
                        }
                    }
                    ClipKind::Transform { actor_id, keys } => {
                        if let Some(value) = sample_transform(keys, local) {
                            if let Some(entry) = transform_acc
                                .iter_mut()
                                .find(|(id, _, _, _, _)| id == actor_id)
                            {
                                entry.1 += weight;
                                for axis in 0..3 {
                                    entry.2[axis] += weight * value.position_mm[axis];
                                }
                                entry.3 += weight * value.yaw_deg;
                                entry.4 += weight * value.scale;
                            } else {
                                transform_acc.push((
                                    *actor_id,
                                    weight,
                                    [
                                        weight * value.position_mm[0],
                                        weight * value.position_mm[1],
                                        weight * value.position_mm[2],
                                    ],
                                    weight * value.yaw_deg,
                                    weight * value.scale,
                                ));
                            }
                        }
                    }
                    ClipKind::Camera { keys } => {
                        if let Some(camera) = sample_camera(keys, local) {
                            let acc = camera_acc.get_or_insert((0.0, [0.0; 3], 0.0, 0.0, 0.0));
                            acc.0 += weight;
                            for axis in 0..3 {
                                acc.1[axis] += weight * camera.target_mm[axis];
                            }
                            acc.2 += weight * camera.yaw_deg;
                            acc.3 += weight * camera.pitch_deg;
                            acc.4 += weight * camera.distance_mm;
                        }
                    }
                    ClipKind::Audio { .. } | ClipKind::Video { .. } => {}
                }
            }
        }
        // Highest-weight skeletal actor wins; ties keep the earlier track.
        let mut chosen_skeleton: Option<(u64, f32, Vec<SkeletonClipSample>)> = None;
        for (actor, entries) in skeleton_acc {
            let weight: f32 = entries.iter().map(|entry| entry.1).sum();
            if chosen_skeleton
                .as_ref()
                .is_none_or(|current| weight > current.1)
            {
                chosen_skeleton = Some((actor, weight, entries));
            }
        }
        if let Some((actor, _, mut entries)) = chosen_skeleton {
            if !entries.is_empty() {
                // Dominant weight first; near-equal weights (50/50 overlap)
                // keep the earlier clip as pose A via the stable sort.
                entries.sort_by(|a, b| {
                    if (a.1 - b.1).abs() <= 1.0e-4 {
                        std::cmp::Ordering::Equal
                    } else {
                        b.1.total_cmp(&a.1)
                    }
                });
                if entries.iter().all(|entry| entry.1 <= 1.0e-6) {
                    entries.clear();
                } else {
                    entries.retain(|entry| entry.1 > 1.0e-6);
                }
                if entries.len() > MAX_SKELETON_BLEND_POSES {
                    entries.truncate(MAX_SKELETON_BLEND_POSES);
                }
            }
            let kept_total: f32 = entries.iter().map(|entry| entry.1).sum();
            let weighted_time: f32 = entries.iter().map(|entry| entry.1 * entry.2).sum();
            if kept_total > 1.0e-6 {
                sample.skeleton = Some((actor, weighted_time / kept_total));
                if entries.len() >= 2 {
                    let mut poses = [SampledSkeletonPose::default(); MAX_SKELETON_BLEND_POSES];
                    let mut accumulated = 0.0f32;
                    let pose_count = entries.len();
                    for (slot, &(clip_id, weight, time_s)) in entries.iter().enumerate() {
                        let normalized = if slot + 1 == pose_count {
                            (1.0 - accumulated).max(0.0)
                        } else {
                            (weight / kept_total).clamp(0.0, 1.0)
                        };
                        poses[slot] = SampledSkeletonPose {
                            clip_id,
                            time_s,
                            weight: normalized,
                        };
                        accumulated += normalized;
                    }
                    sample.skeleton_blend = Some(SampledSkeletonBlend {
                        actor_id: actor,
                        clip_a: poses[0].clip_id,
                        clip_b: poses[1].clip_id,
                        time_a_s: poses[0].time_s,
                        time_b_s: poses[1].time_s,
                        weight_b: poses[1].weight,
                        poses,
                        pose_count,
                    });
                }
            }
        }
        transform_acc.sort_by_key(|entry| entry.0);
        for (actor_id, weight, position, yaw, scale) in transform_acc {
            if weight <= 1.0e-6 {
                continue;
            }
            sample.transforms.push(SampledTransform {
                actor_id,
                position_mm: [
                    position[0] / weight,
                    position[1] / weight,
                    position[2] / weight,
                ],
                yaw_deg: yaw / weight,
                scale: scale / weight,
            });
        }
        if let Some((weight, target, yaw, pitch, distance)) = camera_acc
            && weight > 1.0e-6
        {
            sample.camera = Some(ViewportCamera {
                target_mm: [target[0] / weight, target[1] / weight, target[2] / weight],
                yaw_deg: yaw / weight,
                pitch_deg: pitch / weight,
                distance_mm: distance / weight,
            });
        }
        sample
    }

    /// Normalized crossfade weight of `clip_id` at the playhead when it
    /// overlaps another clip on the same track (`None` when not blending).
    pub fn clip_blend_weight(&self, clip_id: u64) -> Option<f32> {
        let (track_index, _) = self.find_clip(clip_id)?;
        let track = self.tracks.get(track_index)?;
        let active = active_clip_weights(track, self.playhead_s);
        if active.len() <= 1 {
            return None;
        }
        active
            .iter()
            .find(|(index, _)| track.clips[*index].id == clip_id)
            .map(|(_, weight)| *weight)
    }

    /// Crossfade curve stored on `clip_id` (used when it is the incoming clip
    /// of an overlap).
    pub fn clip_fade_curve(&self, clip_id: u64) -> Option<FadeCurve> {
        let (track_index, clip_index) = self.find_clip(clip_id)?;
        self.tracks
            .get(track_index)?
            .clips
            .get(clip_index)
            .map(|clip| clip.fade_curve)
    }

    /// Sets the crossfade curve of `clip_id`; returns whether `clip_id` exists.
    pub fn set_clip_fade_curve(&mut self, clip_id: u64, curve: FadeCurve) -> bool {
        let Some((track_index, clip_index)) = self.find_clip(clip_id) else {
            return false;
        };
        let Some(clip) = self
            .tracks
            .get_mut(track_index)
            .and_then(|track| track.clips.get_mut(clip_index))
        else {
            return false;
        };
        if clip.fade_curve != curve {
            clip.fade_curve = curve;
            self.dirty = true;
        }
        true
    }

    /// Cycles `clip_id`'s crossfade curve (`Linear → Smooth → EaseIn →
    /// EaseOut → Linear`) and returns the new curve.
    pub fn cycle_clip_fade_curve(&mut self, clip_id: u64) -> Option<FadeCurve> {
        let next = self.clip_fade_curve(clip_id)?.next();
        self.set_clip_fade_curve(clip_id, next);
        Some(next)
    }

    /// Whether `clip_id` overlaps any other clip on its track.
    pub fn clip_overlaps(&self, clip_id: u64) -> bool {
        let Some((track_index, clip_index)) = self.find_clip(clip_id) else {
            return false;
        };
        let Some(track) = self.tracks.get(track_index) else {
            return false;
        };
        let Some(clip) = track.clips.get(clip_index) else {
            return false;
        };
        track.clips.iter().enumerate().any(|(index, other)| {
            index != clip_index
                && other.start_s < clip.end_s() - 1.0e-4
                && other.end_s() > clip.start_s + 1.0e-4
        })
    }

    /// Clip whose `fade_curve` owns the transition involving `clip_id`: the
    /// clip itself when it has an overlapping predecessor (it is the incoming
    /// clip), otherwise the earliest overlapping successor (which owns the
    /// transition when `clip_id` is the outgoing clip). `None` when `clip_id`
    /// has no overlap.
    pub fn clip_fade_target(&self, clip_id: u64) -> Option<u64> {
        let (track_index, clip_index) = self.find_clip(clip_id)?;
        let track = self.tracks.get(track_index)?;
        let clip = track.clips.get(clip_index)?;
        let has_previous = track.clips[..clip_index]
            .iter()
            .any(|other| other.end_s() > clip.start_s + 1.0e-4);
        if has_previous {
            return Some(clip_id);
        }
        track.clips[clip_index + 1..]
            .iter()
            .filter(|other| other.start_s < clip.end_s() - 1.0e-4)
            .min_by(|a, b| a.start_s.total_cmp(&b.start_s))
            .map(|other| other.id)
    }
}

/// Active clips on `track` at `t` with normalized crossfade weights. When two
/// clips overlap, the incoming clip's [`FadeCurve`] shapes both ramps: the
/// later clip rises `curve(u)` and the earlier clips fall `curve(1 - u)` over
/// the overlap, where `u` is the progress from the later clip's start. Weights
/// are normalized afterwards, so nonlinear curves preserve a total of 1.
fn active_clip_weights(track: &SequenceTrack, t: f32) -> Vec<(usize, f32)> {
    let active: Vec<(usize, &SequenceClip)> = track
        .clips
        .iter()
        .enumerate()
        .filter(|(_, clip)| t >= clip.start_s && t < clip.end_s())
        .collect();
    if active.is_empty() {
        return Vec::new();
    }
    let mut weights = vec![1.0_f32; active.len()];
    for i in 0..active.len() {
        let clip = active[i].1;
        let prev_end = active[..i]
            .iter()
            .map(|(_, previous)| previous.end_s())
            .fold(f32::NEG_INFINITY, f32::max);
        if prev_end > clip.start_s {
            let overlap_end = clip.end_s().min(prev_end);
            let span = overlap_end - clip.start_s;
            if span > 1.0e-4 {
                let u = ((t - clip.start_s) / span).clamp(0.0, 1.0);
                weights[i] *= clip.fade_curve.apply(u);
            }
        }
        let mut incoming: Option<&SequenceClip> = None;
        for (_, other) in &active[i + 1..] {
            if other.start_s < clip.end_s() - 1.0e-4
                && incoming.is_none_or(|next| other.start_s < next.start_s)
            {
                incoming = Some(other);
            }
        }
        if let Some(next) = incoming {
            let next_end = active[i + 1..]
                .iter()
                .map(|(_, other)| other.end_s())
                .fold(f32::NEG_INFINITY, f32::max);
            let overlap_end = clip.end_s().min(next_end);
            let span = overlap_end - next.start_s;
            if span > 1.0e-4 {
                let u = ((t - next.start_s) / span).clamp(0.0, 1.0);
                weights[i] *= next.fade_curve.apply(1.0 - u);
            }
        }
    }
    let sum: f32 = weights.iter().sum();
    if sum > 1.0e-5 {
        for weight in &mut weights {
            *weight /= sum;
        }
    } else if let Some(last) = weights.last_mut() {
        *last = 1.0;
    }
    active
        .into_iter()
        .zip(weights)
        .map(|((index, _), weight)| (index, weight))
        .collect()
}

fn clip_max_duration(clip: &SequenceClip, timeline_duration: f32) -> f32 {
    match &clip.kind {
        ClipKind::Skeleton {
            source_duration_s, ..
        }
        | ClipKind::Audio {
            source_duration_s, ..
        }
        | ClipKind::Video {
            source_duration_s, ..
        } => (*source_duration_s).max(0.2),
        ClipKind::Transform { .. } | ClipKind::Camera { .. } => {
            (timeline_duration - clip.start_s).max(0.2)
        }
    }
}

fn trim_clip_keys_right(clip: &mut SequenceClip) {
    let duration = clip.duration_s;
    match &mut clip.kind {
        ClipKind::Skeleton { .. } | ClipKind::Audio { .. } | ClipKind::Video { .. } => {}
        ClipKind::Transform { keys, .. } => *keys = trim_transform_keys_right(keys, duration),
        ClipKind::Camera { keys } => *keys = trim_camera_keys_right(keys, duration),
    }
}

fn trim_transform_keys_right(keys: &[TransformKey], duration: f32) -> Vec<TransformKey> {
    if keys.is_empty() {
        return Vec::new();
    }
    let mut out: Vec<TransformKey> = keys
        .iter()
        .filter(|key| key.time_s <= duration + 1.0e-4)
        .map(|key| {
            let mut kept = key.clone();
            if kept.time_s > duration {
                kept.time_s = duration;
            }
            kept
        })
        .collect();
    if out.is_empty() {
        let mut first = keys[0].clone();
        first.time_s = 0.0;
        out.push(first);
        return out;
    }
    let last_time = out.last().map(|key| key.time_s).unwrap_or(0.0);
    if last_time < duration - 1.0e-3
        && let Some(mut boundary) = sample_transform(keys, duration)
    {
        boundary.time_s = duration;
        out.push(boundary);
    }
    out
}

fn trim_camera_keys_right(keys: &[CameraKey], duration: f32) -> Vec<CameraKey> {
    if keys.is_empty() {
        return Vec::new();
    }
    let mut out: Vec<CameraKey> = keys
        .iter()
        .filter(|key| key.time_s <= duration + 1.0e-4)
        .map(|key| {
            let mut kept = key.clone();
            if kept.time_s > duration {
                kept.time_s = duration;
            }
            kept
        })
        .collect();
    if out.is_empty() {
        let mut first = keys[0].clone();
        first.time_s = 0.0;
        out.push(first);
        return out;
    }
    let last_time = out.last().map(|key| key.time_s).unwrap_or(0.0);
    if last_time < duration - 1.0e-3
        && let Some(camera) = sample_camera(keys, duration)
    {
        out.push(CameraKey {
            time_s: duration,
            camera,
            ..Default::default()
        });
    }
    out
}

/// Re-bases transform keys after trimming `offset` seconds from the left:
/// content at old local `offset` becomes a key at 0, later keys shift left,
/// and keys before the new in point are dropped.
fn trim_transform_keys_left(
    keys: &[TransformKey],
    offset: f32,
    duration: f32,
) -> Vec<TransformKey> {
    if keys.is_empty() {
        return Vec::new();
    }
    let offset = offset.max(0.0);
    let mut out = Vec::new();
    if let Some(mut boundary) = sample_transform(keys, offset) {
        boundary.time_s = 0.0;
        out.push(boundary);
    }
    for key in keys {
        let time = key.time_s - offset;
        if time > 1.0e-4 && time <= duration + 1.0e-4 {
            let mut shifted = key.clone();
            shifted.time_s = time.min(duration);
            out.push(shifted);
        }
    }
    out.sort_by(|a, b| a.time_s.total_cmp(&b.time_s));
    out
}

fn trim_camera_keys_left(keys: &[CameraKey], offset: f32, duration: f32) -> Vec<CameraKey> {
    if keys.is_empty() {
        return Vec::new();
    }
    let offset = offset.max(0.0);
    let mut out = Vec::new();
    if let Some(camera) = sample_camera(keys, offset) {
        out.push(CameraKey {
            time_s: 0.0,
            camera,
            ..Default::default()
        });
    }
    for key in keys {
        let time = key.time_s - offset;
        if time > 1.0e-4 && time <= duration + 1.0e-4 {
            out.push(CameraKey {
                time_s: time.min(duration),
                camera: key.camera,
                ..Default::default()
            });
        }
    }
    out.sort_by(|a, b| a.time_s.total_cmp(&b.time_s));
    out
}

fn handles_finite<const N: usize>(handles: &[[f32; 4]; N]) -> bool {
    handles
        .iter()
        .all(|handle| handle.iter().all(|value| value.is_finite()))
}

fn transform_channel_value(key: &TransformKey, channel: usize) -> f32 {
    match channel {
        0 => key.position_mm[0],
        1 => key.position_mm[1],
        2 => key.position_mm[2],
        3 => key.yaw_deg,
        _ => key.scale,
    }
}

fn camera_channel_value(key: &CameraKey, channel: usize) -> f32 {
    match channel {
        0 => key.camera.target_mm[0],
        1 => key.camera.target_mm[1],
        2 => key.camera.target_mm[2],
        3 => key.camera.yaw_deg,
        4 => key.camera.pitch_deg,
        _ => key.camera.distance_mm,
    }
}

/// Auto-clamped slope (Fritsch-Carlson monotone cubic) at `values[index]`.
/// Endpoints and local extrema get a flat slope so the segment never
/// overshoots its neighbours.
fn auto_clamped_slope(values: &[(f32, f32)], index: usize) -> f32 {
    let count = values.len();
    if count < 2 || index == 0 || index + 1 >= count {
        return 0.0;
    }
    let (t_prev, v_prev) = values[index - 1];
    let (t, v) = values[index];
    let (t_next, v_next) = values[index + 1];
    let h0 = (t - t_prev).max(1.0e-6);
    let h1 = (t_next - t).max(1.0e-6);
    let d0 = (v - v_prev) / h0;
    let d1 = (v_next - v) / h1;
    if d0 * d1 <= 0.0 {
        return 0.0;
    }
    let w1 = 2.0 * h1 + h0;
    let w2 = h1 + 2.0 * h0;
    (w1 + w2) / (w1 / d0 + w2 / d1)
}

fn hermite_value(local_t: f32, t0: f32, t1: f32, v0: f32, v1: f32, m0: f32, m1: f32) -> f32 {
    let span = (t1 - t0).max(1.0e-6);
    let s = ((local_t - t0) / span).clamp(0.0, 1.0);
    let s2 = s * s;
    let s3 = s2 * s;
    (2.0 * s3 - 3.0 * s2 + 1.0) * v0
        + (s3 - 2.0 * s2 + s) * span * m0
        + (-2.0 * s3 + 3.0 * s2) * v1
        + (s3 - s2) * span * m1
}

/// Computes the auto-clamped handle offset `(dt, dv)` for a key/channel (used
/// by the curve editor to draw the derived handles of `AutoClamped` keys).
pub(crate) fn auto_clamped_handle_delta(
    times: &[f32],
    values: &[f32],
    index: usize,
    is_out: bool,
) -> Option<(f32, f32)> {
    if index >= times.len() || index >= values.len() || times.len() != values.len() {
        return None;
    }
    let pairs: Vec<(f32, f32)> = times.iter().copied().zip(values.iter().copied()).collect();
    let slope = auto_clamped_slope(&pairs, index);
    if is_out {
        let next = *times.get(index + 1)?;
        let dt = ((next - times[index]) / 3.0).max(0.01);
        Some((dt, slope * dt))
    } else {
        let prev = *times.get(index.checked_sub(1)?)?;
        let dt = ((times[index] - prev) / 3.0).max(0.01);
        Some((dt, -slope * dt))
    }
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn cubic_bezier(p0: f32, p1: f32, p2: f32, p3: f32, u: f32) -> f32 {
    let v = 1.0 - u;
    v * v * v * p0 + 3.0 * v * v * u * p1 + 3.0 * v * u * u * p2 + u * u * u * p3
}

fn bezier_curve_u(x1: f32, x2: f32, x: f32) -> f32 {
    let mut low = 0.0_f32;
    let mut high = 1.0_f32;
    for _ in 0..24 {
        let mid = (low + high) * 0.5;
        if cubic_bezier(0.0, x1, x2, 1.0, mid) < x {
            low = mid;
        } else {
            high = mid;
        }
    }
    (low + high) * 0.5
}

/// Evaluates one curve segment between two keys at `local_t`.
#[allow(clippy::too_many_arguments)]
fn sample_segment(
    local_t: f32,
    t0: f32,
    t1: f32,
    v0: f32,
    v1: f32,
    interp: KeyInterp,
    out_handle: [f32; 4],
    in_handle: [f32; 4],
) -> f32 {
    let span = (t1 - t0).max(1.0e-6);
    let u = ((local_t - t0) / span).clamp(0.0, 1.0);
    match interp {
        KeyInterp::Linear | KeyInterp::AutoClamped => lerp(v0, v1, u),
        KeyInterp::Stepped => v0,
        KeyInterp::Ease => lerp(v0, v1, u * u * (3.0 - 2.0 * u)),
        KeyInterp::Bezier => {
            let out_t = if out_handle[2] > 1.0e-5 {
                out_handle[2]
            } else {
                span / 3.0
            };
            let in_t = if in_handle[0] > 1.0e-5 {
                in_handle[0]
            } else {
                span / 3.0
            };
            let x1 = (out_t / span).clamp(0.0, 1.0);
            let x2 = (1.0 - in_t / span).clamp(0.0, 1.0).max(x1);
            let curve_u = bezier_curve_u(x1, x2, u);
            let out_v = if out_handle[2] > 1.0e-5 {
                out_handle[3]
            } else {
                0.0
            };
            let in_v = if in_handle[0] > 1.0e-5 {
                in_handle[1]
            } else {
                0.0
            };
            cubic_bezier(v0, v0 + out_v, v1 + in_v, v1, curve_u)
        }
    }
}

fn sample_transform_channel(keys: &[TransformKey], local_t: f32, channel: usize) -> Option<f32> {
    if keys.is_empty() || channel >= 5 {
        return None;
    }
    if local_t <= keys[0].time_s {
        return Some(transform_channel_value(&keys[0], channel));
    }
    for (index, pair) in keys.windows(2).enumerate() {
        if local_t < pair[1].time_s {
            let v0 = transform_channel_value(&pair[0], channel);
            let v1 = transform_channel_value(&pair[1], channel);
            if pair[0].interp == KeyInterp::AutoClamped {
                let values: Vec<(f32, f32)> = keys
                    .iter()
                    .map(|key| (key.time_s, transform_channel_value(key, channel)))
                    .collect();
                let m0 = auto_clamped_slope(&values, index);
                let m1 = auto_clamped_slope(&values, index + 1);
                return Some(hermite_value(
                    local_t,
                    pair[0].time_s,
                    pair[1].time_s,
                    v0,
                    v1,
                    m0,
                    m1,
                ));
            }
            return Some(sample_segment(
                local_t,
                pair[0].time_s,
                pair[1].time_s,
                v0,
                v1,
                pair[0].interp,
                pair[0].handles[channel],
                pair[1].handles[channel],
            ));
        }
    }
    keys.last().map(|key| transform_channel_value(key, channel))
}

fn sample_camera_channel(keys: &[CameraKey], local_t: f32, channel: usize) -> Option<f32> {
    if keys.is_empty() || channel >= 6 {
        return None;
    }
    if local_t <= keys[0].time_s {
        return Some(camera_channel_value(&keys[0], channel));
    }
    for (index, pair) in keys.windows(2).enumerate() {
        if local_t < pair[1].time_s {
            let v0 = camera_channel_value(&pair[0], channel);
            let v1 = camera_channel_value(&pair[1], channel);
            if pair[0].interp == KeyInterp::AutoClamped {
                let values: Vec<(f32, f32)> = keys
                    .iter()
                    .map(|key| (key.time_s, camera_channel_value(key, channel)))
                    .collect();
                let m0 = auto_clamped_slope(&values, index);
                let m1 = auto_clamped_slope(&values, index + 1);
                return Some(hermite_value(
                    local_t,
                    pair[0].time_s,
                    pair[1].time_s,
                    v0,
                    v1,
                    m0,
                    m1,
                ));
            }
            return Some(sample_segment(
                local_t,
                pair[0].time_s,
                pair[1].time_s,
                v0,
                v1,
                pair[0].interp,
                pair[0].handles[channel],
                pair[1].handles[channel],
            ));
        }
    }
    keys.last().map(|key| camera_channel_value(key, channel))
}

fn sample_transform(keys: &[TransformKey], local_t: f32) -> Option<TransformKey> {
    if keys.is_empty() {
        return None;
    }
    let position_mm = [
        sample_transform_channel(keys, local_t, 0)?,
        sample_transform_channel(keys, local_t, 1)?,
        sample_transform_channel(keys, local_t, 2)?,
    ];
    let yaw_deg = sample_transform_channel(keys, local_t, 3)?;
    let scale = sample_transform_channel(keys, local_t, 4)?;
    Some(TransformKey {
        time_s: local_t,
        position_mm,
        yaw_deg,
        scale,
        ..Default::default()
    })
}

fn sample_camera(keys: &[CameraKey], local_t: f32) -> Option<ViewportCamera> {
    if keys.is_empty() {
        return None;
    }
    Some(ViewportCamera {
        target_mm: [
            sample_camera_channel(keys, local_t, 0)?,
            sample_camera_channel(keys, local_t, 1)?,
            sample_camera_channel(keys, local_t, 2)?,
        ],
        yaw_deg: sample_camera_channel(keys, local_t, 3)?,
        pitch_deg: sample_camera_channel(keys, local_t, 4)?,
        distance_mm: sample_camera_channel(keys, local_t, 5)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn default_sequence() -> AnimationSequence {
        AnimationSequence::new_default(
            1,
            [0.0, 1600.0, -6800.0],
            -18.0,
            1.5,
            Some(("SentinelSway", 2.0)),
        )
    }

    #[test]
    fn split_upsert_delete_keyframes_and_edit_on_timeline() {
        let mut sequence = default_sequence();
        // Upsert a transform keyframe at 2.0 s local then delete it.
        let transform_clip = sequence.tracks[1].clips[0].id;
        assert!(sequence.upsert_transform_key(
            transform_clip,
            TransformKey {
                time_s: 2.0,
                position_mm: [100.0, 1700.0, -6700.0],
                yaw_deg: 15.0,
                scale: 1.6,
                ..Default::default()
            }
        ));
        assert_eq!(sequence.tracks[1].clips[0].kind.key_count(), 6);
        // Upsert near the same time updates instead of duplicating.
        assert!(sequence.upsert_transform_key(
            transform_clip,
            TransformKey {
                time_s: 2.01,
                position_mm: [120.0, 1710.0, -6700.0],
                yaw_deg: 16.0,
                scale: 1.61,
                ..Default::default()
            }
        ));
        assert_eq!(sequence.tracks[1].clips[0].kind.key_count(), 6);
        assert!(sequence.delete_keyframe(transform_clip, 2));
        assert_eq!(sequence.tracks[1].clips[0].kind.key_count(), 5);
        assert!(!sequence.delete_keyframe(transform_clip, 99));
        let camera_clip = sequence.tracks[2].clips[0].id;
        assert!(sequence.upsert_camera_key(
            camera_clip,
            CameraKey {
                time_s: 1.0,
                camera: ViewportCamera::default(),
                ..Default::default()
            }
        ));
        assert_eq!(sequence.tracks[2].clips[0].kind.key_count(), 6);
        // Skeleton clips have no editable keyframes.
        let skeleton_clip = sequence.tracks[0].clips[0].id;
        assert!(!sequence.upsert_transform_key(
            skeleton_clip,
            TransformKey {
                time_s: 0.0,
                position_mm: [0.0; 3],
                yaw_deg: 0.0,
                scale: 1.0,
                ..Default::default()
            }
        ));

        // Split a transform clip at playhead 2.4 s (0.4 + 2.0 local).
        sequence.select_clip(Some(transform_clip));
        let before_count = sequence.tracks[1].clips.len();
        sequence.seek(2.4);
        assert!(sequence.split_selected_clip_at_playhead());
        assert_eq!(sequence.tracks[1].clips.len(), before_count + 1);
        let left = sequence.tracks[1]
            .clips
            .iter()
            .find(|clip| clip.id == transform_clip)
            .unwrap();
        assert!((left.start_s - 0.4).abs() < 1e-4);
        assert!((left.duration_s - 2.0).abs() < 1e-4);
        assert_eq!(left.kind.key_times().last().copied(), Some(2.0));
        let right_id = sequence.selected_clip.unwrap();
        assert_ne!(right_id, transform_clip);
        let right = sequence
            .tracks
            .iter()
            .flat_map(|track| track.clips.iter())
            .find(|clip| clip.id == right_id)
            .unwrap();
        assert!((right.start_s - 2.4).abs() < 1e-4);
        assert!((right.duration_s - 3.2).abs() < 1e-4);
        assert_eq!(right.kind.key_times().first().copied(), Some(0.0));
        // Continuity: sample just before and after the split match.
        sequence.seek(2.399);
        let before = sequence.sample().transforms[0].position_mm;
        sequence.seek(2.401);
        let after = sequence.sample().transforms[0].position_mm;
        for axis in 0..3 {
            assert!((before[axis] - after[axis]).abs() < 20.0);
        }
        // Too close to clip edge: split refused.
        sequence.seek(0.45);
        sequence.select_clip(Some(transform_clip));
        assert!(!sequence.split_selected_clip_at_playhead());

        // Split skeleton clip at 0.9 s.
        sequence.select_clip(Some(skeleton_clip));
        sequence.seek(0.9);
        let before_skeleton = sequence.tracks[0].clips.len();
        assert!(sequence.split_selected_clip_at_playhead());
        assert_eq!(sequence.tracks[0].clips.len(), before_skeleton + 1);
        let left_sk = sequence.tracks[0]
            .clips
            .iter()
            .find(|clip| clip.id == skeleton_clip)
            .unwrap();
        assert!((left_sk.duration_s - 0.9).abs() < 1e-4);
        let right_sk_id = sequence.selected_clip.unwrap();
        let right_sk = sequence
            .tracks
            .iter()
            .flat_map(|track| track.clips.iter())
            .find(|clip| clip.id == right_sk_id)
            .unwrap();
        assert!((right_sk.start_s - 0.9).abs() < 1e-4);
        assert!((right_sk.duration_s - 0.9).abs() < 1e-4);
        // Split skeleton clip is valid JSON too.
        let json = sequence.to_json().unwrap();
        assert!(AnimationSequence::from_json(&json).is_ok());
    }

    #[test]
    fn keyframe_group_move_snaps_to_bounds_and_batch_delete_keeps_one() {
        let mut sequence = default_sequence();
        let transform_id = sequence
            .tracks
            .iter()
            .find(|track| track.kind == TrackKind::Transform)
            .expect("transform track")
            .clips[0]
            .id;
        let camera_id = sequence
            .tracks
            .iter()
            .find(|track| track.kind == TrackKind::Camera)
            .expect("camera track")
            .clips[0]
            .id;
        fn clip_key_times(sequence: &AnimationSequence, clip_id: u64) -> Vec<f32> {
            let (t, c) = sequence.find_clip(clip_id).unwrap();
            sequence.tracks[t].clips[c].kind.key_times()
        }
        assert_eq!(
            clip_key_times(&sequence, transform_id),
            vec![0.0, 1.3, 2.6, 3.9, 5.2]
        );
        assert_eq!(
            clip_key_times(&sequence, camera_id),
            vec![0.0, 2.4, 4.8, 6.4, 8.0]
        );
        assert_eq!(sequence.key_local_time(transform_id, 2), Some(2.6));
        assert_eq!(sequence.key_local_time(transform_id, 99), None);

        // Move two adjacent transform keys and one camera key rigidly by +0.5.
        let originals = vec![
            (transform_id, 1, 1.3),
            (transform_id, 2, 2.6),
            (camera_id, 1, 2.4),
        ];
        let applied = sequence
            .apply_keyframe_group_delta(&originals, 0.5)
            .expect("applied");
        assert!((applied - 0.5).abs() < 1e-4, "applied={applied}");
        let transformed = clip_key_times(&sequence, transform_id);
        assert!((transformed[1] - 1.8).abs() < 1e-4);
        assert!((transformed[2] - 3.1).abs() < 1e-4);
        assert!((transformed[3] - 3.9).abs() < 1e-4);
        let camera = clip_key_times(&sequence, camera_id);
        assert!((camera[1] - 2.9).abs() < 1e-4);
        assert!((camera[2] - 4.8).abs() < 1e-4);

        // Further +5.0 clamps at the first unselected neighbour: key 2 may not
        // pass transform key 3 (3.9 - 0.02) so the whole group shifts by +1.28.
        let applied = sequence
            .apply_keyframe_group_delta(&originals, 5.0)
            .expect("clamped");
        assert!((applied - 1.28).abs() < 1e-3, "clamped applied={applied}");
        let transformed = clip_key_times(&sequence, transform_id);
        assert!((transformed[1] - 2.58).abs() < 1e-3);
        assert!((transformed[2] - 3.88).abs() < 1e-3);
        assert!((transformed[3] - 3.9).abs() < 1e-3);
        assert!((clip_key_times(&sequence, camera_id)[1] - 3.68).abs() < 1e-3);

        // Non-contiguous selection cannot cross the unselected key between
        // (transform key 2 at 3.88 stays put, key 3 stops at 5.2 - 0.02).
        let originals = vec![(transform_id, 1, 1.3), (transform_id, 3, 3.9)];
        let applied = sequence
            .apply_keyframe_group_delta(&originals, 5.0)
            .expect("clamped pair");
        assert!((applied - 1.28).abs() < 1e-3, "pair applied={applied}");
        let transformed = clip_key_times(&sequence, transform_id);
        assert!((transformed[1] - 2.58).abs() < 1e-3);
        assert!((transformed[2] - 3.88).abs() < 1e-3);
        assert!((transformed[3] - 5.18).abs() < 1e-3);
        assert!((transformed[4] - 5.2).abs() < 1e-3);

        // Batch delete: transform keys 2,3,4 + camera key 4 -> 4 removed.
        let removed = sequence.delete_keyframes(&[
            (transform_id, 2),
            (transform_id, 3),
            (transform_id, 4),
            (camera_id, 4),
        ]);
        assert_eq!(removed, 4);
        assert_eq!(clip_key_times(&sequence, transform_id).len(), 2);
        assert_eq!(clip_key_times(&sequence, camera_id).len(), 4);
        // Selecting every remaining transform key keeps the first key.
        let all: Vec<(u64, usize)> = (0..2).map(|i| (transform_id, i)).collect();
        let removed = sequence.delete_keyframes(&all);
        assert_eq!(removed, 1);
        assert_eq!(clip_key_times(&sequence, transform_id), vec![0.0]);
        assert_eq!(sequence.delete_keyframes(&all), 0);
        assert_eq!(sequence.key_local_time(transform_id, 0), Some(0.0));

        // Rejects empty / invalid selections.
        assert!(sequence.apply_keyframe_group_delta(&[], 0.5).is_none());
        assert!(
            sequence
                .apply_keyframe_group_delta(&[(transform_id, 9, 0.0)], 0.5)
                .is_none()
        );
    }

    #[test]
    fn animation_json_round_trips_and_rejects_invalid_documents() {
        let sequence = default_sequence();
        let json = sequence.to_json().unwrap();
        assert!(json.contains("\"trit-animation 1\""));
        let mut loaded = AnimationSequence::from_json(&json).unwrap();
        assert_eq!(loaded.fps, sequence.fps);
        assert_eq!(loaded.duration_s, sequence.duration_s);
        assert!(!loaded.playing);
        assert_eq!(loaded.tracks.len(), sequence.tracks.len());
        assert_eq!(loaded.tracks[0].kind, TrackKind::Skeleton);
        assert_eq!(
            loaded.tracks[1].clips[0].kind.key_times(),
            sequence.tracks[1].clips[0].kind.key_times()
        );
        assert_eq!(loaded.tracks[2].kind, TrackKind::Camera);
        assert!(loaded.next_id > 0);
        // Loaded sequence can still create clips without id collisions.
        let before = loaded.tracks[1].clips[0].id;
        loaded.select_clip(Some(before));
        assert!(loaded.duplicate_selected_clip());
        assert_ne!(loaded.selected_clip, Some(before));

        assert!(AnimationSequence::from_json("{bad json").is_err());
        assert!(
            AnimationSequence::from_json(&json.replace("trit-animation 1", "other 9")).is_err()
        );
        assert!(
            AnimationSequence::from_json(
                &json.replace("\"duration_s\": 8.0", "\"duration_s\": 0.0")
            )
            .is_err()
        );
        // Unsorted keyframes are rejected.
        let unsorted = json.replace("\"time_s\": 1.3", "\"time_s\": 9.9");
        assert!(AnimationSequence::from_json(&unsorted).is_err());
        // Clips beyond the timeline duration are rejected.
        let overflow = json.replace("\"duration_s\": 5.2", "\"duration_s\": 9.2");
        assert!(AnimationSequence::from_json(&overflow).is_err());
    }

    #[test]
    fn default_sequence_has_skeleton_transform_and_camera_tracks() {
        let sequence = default_sequence();
        assert_eq!(sequence.tracks.len(), 3);
        assert_eq!(sequence.tracks[0].kind, TrackKind::Skeleton);
        assert_eq!(sequence.tracks[0].clips.len(), 3);
        assert_eq!(sequence.tracks[1].kind, TrackKind::Transform);
        assert_eq!(sequence.tracks[1].clips[0].kind.key_count(), 5);
        assert_eq!(sequence.tracks[2].kind, TrackKind::Camera);
        assert_eq!(sequence.tracks[2].clips[0].kind.key_count(), 5);
        assert!(sequence.selected_clip().is_some());
        assert_eq!(sequence.tracks[0].clips[0].duration_s, 1.8);
        assert_eq!(sequence.tracks[0].clips[0].end_s(), 1.8);
    }

    #[test]
    fn advance_loops_and_samples_skeleton_transform_camera() {
        let mut sequence = default_sequence();
        // Skeleton clip 1 (0..1.8 s) loops at 2.0 s source.
        sequence.seek(0.9);
        let sample = sequence.sample();
        assert_eq!(sample.skeleton, Some((1, 0.9)));
        // Transform clip starts at 0.4 s; at playhead 0.4 + 1.3 = 1.7 s we hit
        // the second keyframe exactly.
        sequence.seek(1.7);
        let sample = sequence.sample();
        let transform = sample
            .transforms
            .iter()
            .find(|value| value.actor_id == 1)
            .unwrap();
        assert!((transform.position_mm[1] - 1880.0).abs() < 1e-3);
        assert!((transform.yaw_deg - 6.0).abs() < 1e-3);
        assert!((transform.scale - 1.5 * 1.12).abs() < 1e-3);
        // Camera interpolation at the first camera key (playhead 0).
        sequence.seek(0.0);
        let camera = sequence.sample().camera.unwrap();
        assert_eq!(camera, ViewportCamera::default());
        sequence.seek(2.4);
        let camera = sequence.sample().camera.unwrap();
        assert!((camera.yaw_deg - 34.0).abs() < 1e-3);
        assert!((camera.pitch_deg + 12.0).abs() < 1e-3);
        // Gap between skeletal clips [1.8, 2.2) has no active skeleton clip.
        sequence.seek(1.9);
        assert_eq!(sequence.sample().skeleton, None);

        // Playback advances and loops at duration.
        sequence.seek(7.9);
        sequence.toggle_play();
        assert!(sequence.advance(0.2));
        assert!(
            sequence.playhead_s < 1.0,
            "looped to start: {}",
            sequence.playhead_s
        );
        sequence.looped = false;
        sequence.seek(7.9);
        sequence.playing = true;
        sequence.advance(0.2);
        assert!(!sequence.playing);
        assert_eq!(sequence.playhead_s, 8.0);
    }

    #[test]
    fn clips_can_be_moved_trimmed_duplicated_and_deleted() {
        let mut sequence = default_sequence();
        let skeleton_clip = sequence.tracks[0].clips[0].id;
        sequence.move_clip(skeleton_clip, 1.03);
        let (track, clip) = sequence.find_clip(skeleton_clip).unwrap();
        assert_eq!(sequence.tracks[track].clips[clip].start_s, 1.05);
        // Move past the end clamps to duration - clip duration.
        sequence.move_clip(skeleton_clip, 99.0);
        let (track, clip) = sequence.find_clip(skeleton_clip).unwrap();
        assert_eq!(sequence.tracks[track].clips[clip].start_s, 6.2);

        // Trim skeleton clip: min 0.2 s, max source duration 2.0 s.
        let transform_clip = sequence.tracks[1].clips[0].id;
        sequence.trim_clip_end(transform_clip, 0.5);
        let (track, clip) = sequence.find_clip(transform_clip).unwrap();
        assert_eq!(sequence.tracks[track].clips[clip].duration_s, 0.2);
        sequence.trim_clip_end(transform_clip, 99.0);
        let (track, clip) = sequence.find_clip(transform_clip).unwrap();
        assert_eq!(
            sequence.tracks[track].clips[clip].duration_s,
            8.0 - sequence.tracks[track].clips[clip].start_s
        );
        sequence.select_clip(Some(skeleton_clip));
        sequence.trim_clip_end(skeleton_clip, 99.0);
        let (track, clip) = sequence.find_clip(skeleton_clip).unwrap();
        assert_eq!(sequence.tracks[track].clips[clip].duration_s, 2.0);

        // Duplicate + delete.
        let before = sequence.tracks[0].clips.len();
        sequence.select_clip(Some(skeleton_clip));
        assert!(sequence.duplicate_selected_clip());
        assert_eq!(sequence.tracks[0].clips.len(), before + 1);
        assert!(sequence.selected_clip().is_some());
        let duplicate_id = sequence.selected_clip.unwrap();
        assert_ne!(duplicate_id, skeleton_clip);
        assert!(sequence.delete_selected_clip());
        assert_eq!(sequence.tracks[0].clips.len(), before);
        assert!(sequence.selected_clip.is_none());
    }

    #[test]
    fn keyframes_move_between_neighbours_and_actor_tracks_append() {
        let mut sequence = default_sequence();
        let transform_clip = sequence.tracks[1].clips[0].id;
        // Middle keyframe at 1.3 s moved to 2.0 s stays ordered.
        assert!(sequence.move_keyframe(transform_clip, 1, 2.0));
        let times = sequence.tracks[1].clips[0].kind.key_times();
        assert_eq!(times, vec![0.0, 2.0, 2.6, 3.9, 5.2]);
        // Clamped between neighbours: key 1 cannot pass key 2 (2.6) or key 0.
        assert!(sequence.move_keyframe(transform_clip, 1, 99.0));
        let times = sequence.tracks[1].clips[0].kind.key_times();
        assert!(times[1] < times[2]);
        assert!(sequence.move_keyframe(transform_clip, 1, -5.0));
        let times = sequence.tracks[1].clips[0].kind.key_times();
        assert!(times[1] > times[0]);
        // Skeleton clips have no editable keyframes.
        let skeleton_clip = sequence.tracks[0].clips[0].id;
        assert!(!sequence.move_keyframe(skeleton_clip, 0, 0.5));

        // Add tracks for another actor (with skeleton) — once.
        let before = sequence.tracks.len();
        assert!(sequence.add_actor_track(
            9,
            "sentinel_guard",
            [-950.0, 1600.0, -6900.0],
            -12.0,
            1.5,
            Some(("SentinelSway", 2.0)),
        ));
        assert_eq!(sequence.tracks.len(), before + 2);
        assert!(!sequence.add_actor_track(
            9,
            "sentinel_guard",
            [-950.0, 1600.0, -6900.0],
            -12.0,
            1.5,
            Some(("SentinelSway", 2.0)),
        ));
        // New tracks can be sampled after seeking into their clip.
        sequence.seek(1.2);
        let sample = sequence.sample();
        assert_eq!(sample.skeleton, Some((9, 1.2)));
        assert!(sample.transforms.iter().any(|value| value.actor_id == 9));
    }

    #[test]
    fn curve_interpolation_modes_and_bezier_handles() {
        let mut sequence = default_sequence();
        let transform_id = sequence
            .tracks
            .iter()
            .find(|track| track.kind == TrackKind::Transform)
            .expect("transform track")
            .clips[0]
            .id;
        let camera_id = sequence
            .tracks
            .iter()
            .find(|track| track.kind == TrackKind::Camera)
            .expect("camera track")
            .clips[0]
            .id;
        assert_eq!(sequence.key_channel_value(transform_id, 1, 1), Some(1880.0));
        assert_eq!(
            sequence.key_interp(transform_id, 0),
            Some(KeyInterp::Linear)
        );
        // Linear baseline: local 0.65 is halfway between key 0 (1600) and key 1
        // (1880), so Y = 1740.
        let linear_y = sequence.sample_clip_channel(transform_id, 1, 0.65).unwrap();
        assert!((linear_y - 1740.0).abs() < 0.1, "linear_y={linear_y}");
        // Stepped holds the left key value.
        assert!(sequence.set_key_interp(transform_id, 0, KeyInterp::Stepped));
        let stepped_y = sequence.sample_clip_channel(transform_id, 1, 0.65).unwrap();
        assert!((stepped_y - 1600.0).abs() < 1e-4, "stepped_y={stepped_y}");
        // Ease uses smoothstep: at u = 0.25/1.3 the weight is ~0.0986.
        assert!(sequence.set_key_interp(transform_id, 0, KeyInterp::Ease));
        let u = 0.25 / 1.3;
        let eased_weight = u * u * (3.0 - 2.0 * u);
        let ease_y = sequence.sample_clip_channel(transform_id, 1, 0.25).unwrap();
        assert!(
            (ease_y - (1600.0 + 280.0 * eased_weight)).abs() < 0.1,
            "ease_y={ease_y}"
        );
        // Bezier with auto flat handles behaves like a smooth cubic; explicit
        // out handle raises the value early in the segment.
        assert!(sequence.set_key_interp(transform_id, 0, KeyInterp::Bezier));
        let auto_bezier = sequence.sample_clip_channel(transform_id, 1, 0.25).unwrap();
        assert!(auto_bezier < linear_y, "auto_bezier={auto_bezier}");
        assert_eq!(sequence.key_handle(transform_id, 0, 1), Some([0.0; 4]));
        assert!(sequence.set_key_handle(transform_id, 0, 1, [0.0, 0.0, 0.65, 300.0]));
        assert_eq!(
            sequence.key_handle(transform_id, 0, 1),
            Some([0.0, 0.0, 0.65, 300.0])
        );
        let bent_bezier = sequence.sample_clip_channel(transform_id, 1, 0.25).unwrap();
        let linear_quarter = 1600.0 + 280.0 * (0.25 / 1.3);
        assert!(bent_bezier > linear_quarter, "bent_bezier={bent_bezier}");
        // Editing a channel value clamps legal ranges.
        assert!(sequence.set_key_channel_value(transform_id, 2, 0, 900.0));
        assert_eq!(sequence.key_channel_value(transform_id, 2, 0), Some(900.0));
        assert!(sequence.set_key_channel_value(transform_id, 2, 4, -3.0));
        assert_eq!(sequence.key_channel_value(transform_id, 2, 4), Some(0.05));
        assert!(sequence.set_key_channel_value(transform_id, 2, 4, 1.5));
        assert!(!sequence.set_key_channel_value(transform_id, 2, 99, 1.0));
        assert!(!sequence.set_key_handle(transform_id, 0, 1, [f32::NAN, 0.0, 0.5, 0.0]));
        // Camera curve: ease yaw at local 0.6 of a 2.4 s, 34 deg segment.
        assert!(sequence.set_key_interp(camera_id, 0, KeyInterp::Ease));
        let u = 0.6 / 2.4;
        let w = u * u * (3.0 - 2.0 * u);
        let yaw = sequence.sample_clip_channel(camera_id, 3, 0.6).unwrap();
        assert!((yaw - 34.0 * w).abs() < 0.05, "yaw={yaw}");
        // Curve metadata round-trips through JSON; legacy linear keys omit it.
        let json = sequence.to_json().unwrap();
        assert!(
            json.contains("\"interp\": \"ease\""),
            "missing interp in json"
        );
        assert!(json.contains("\"handles\""), "missing handles in json");
        let restored = AnimationSequence::from_json(&json).unwrap();
        assert_eq!(
            restored.key_interp(transform_id, 0),
            Some(KeyInterp::Bezier)
        );
        assert_eq!(
            restored.key_handle(transform_id, 0, 1),
            Some([0.0, 0.0, 0.65, 300.0])
        );
        let legacy = default_sequence();
        let legacy_json = legacy.to_json().unwrap();
        assert!(!legacy_json.contains("\"interp\""));
        let legacy_restored = AnimationSequence::from_json(&legacy_json).unwrap();
        assert_eq!(
            legacy_restored.key_interp(
                legacy_restored
                    .tracks
                    .iter()
                    .find(|track| track.kind == TrackKind::Transform)
                    .unwrap()
                    .clips[0]
                    .id,
                0
            ),
            Some(KeyInterp::Linear)
        );
    }

    #[test]
    fn overlapping_clips_crossfade_transform_and_camera() {
        let mut sequence = AnimationSequence::empty(8.0);
        let track_id = sequence.alloc_id();
        let clip_a = sequence.alloc_id();
        let clip_b = sequence.alloc_id();
        let camera_track_id = sequence.alloc_id();
        let clip_c = sequence.alloc_id();
        let clip_d = sequence.alloc_id();
        let key = |time_s: f32, x: f32| TransformKey {
            time_s,
            position_mm: [x, 1600.0, -6800.0],
            yaw_deg: 0.0,
            scale: 1.0,
            ..Default::default()
        };
        let cam_key = |time_s: f32, yaw_deg: f32| CameraKey {
            time_s,
            camera: ViewportCamera {
                target_mm: [0.0, 1600.0, -6800.0],
                yaw_deg,
                pitch_deg: 0.0,
                distance_mm: 5000.0,
            },
            ..Default::default()
        };
        sequence.tracks.push(SequenceTrack {
            id: track_id,
            name: "blend transform".to_owned(),
            kind: TrackKind::Transform,
            actor_id: Some(1),
            clips: vec![
                SequenceClip {
                    id: clip_a,
                    name: "A".to_owned(),
                    start_s: 0.0,
                    duration_s: 4.0,
                    fade_curve: FadeCurve::Linear,
                    kind: ClipKind::Transform {
                        actor_id: 1,
                        keys: vec![key(0.0, 0.0), key(4.0, 400.0)],
                    },
                },
                SequenceClip {
                    id: clip_b,
                    name: "B".to_owned(),
                    start_s: 2.0,
                    duration_s: 4.0,
                    fade_curve: FadeCurve::Linear,
                    kind: ClipKind::Transform {
                        actor_id: 1,
                        keys: vec![key(0.0, 1000.0), key(4.0, 1400.0)],
                    },
                },
            ],
        });
        sequence.tracks.push(SequenceTrack {
            id: camera_track_id,
            name: "blend camera".to_owned(),
            kind: TrackKind::Camera,
            actor_id: Some(1),
            clips: vec![
                SequenceClip {
                    id: clip_c,
                    name: "C".to_owned(),
                    start_s: 0.0,
                    duration_s: 4.0,
                    fade_curve: FadeCurve::Linear,
                    kind: ClipKind::Camera {
                        keys: vec![cam_key(0.0, 0.0), cam_key(4.0, 40.0)],
                    },
                },
                SequenceClip {
                    id: clip_d,
                    name: "D".to_owned(),
                    start_s: 2.0,
                    duration_s: 4.0,
                    fade_curve: FadeCurve::Linear,
                    kind: ClipKind::Camera {
                        keys: vec![cam_key(0.0, 100.0), cam_key(4.0, 140.0)],
                    },
                },
            ],
        });
        let x_at = |sequence: &mut AnimationSequence, t: f32| -> f32 {
            sequence.seek(t);
            sequence.sample().transforms[0].position_mm[0]
        };
        let yaw_at = |sequence: &mut AnimationSequence, t: f32| -> f32 {
            sequence.seek(t);
            sequence.sample().camera.expect("camera").yaw_deg
        };
        assert!((x_at(&mut sequence, 1.0) - 100.0).abs() < 0.05);
        assert!((x_at(&mut sequence, 2.0) - 200.0).abs() < 0.05);
        // Overlap [2, 4]: at 3.0 both clips weigh 0.5 -> 0.5*300 + 0.5*1100.
        assert!((x_at(&mut sequence, 3.0) - 700.0).abs() < 0.05);
        // After A ends only B remains (1200 at 4.0, 1300 at 5.0).
        assert!((x_at(&mut sequence, 4.0) - 1200.0).abs() < 0.05);
        assert!((x_at(&mut sequence, 5.0) - 1300.0).abs() < 0.05);
        // Camera blend: C yaw=30, D yaw=110 at t=3 -> 70.
        assert!((yaw_at(&mut sequence, 1.0) - 10.0).abs() < 0.05);
        assert!((yaw_at(&mut sequence, 3.0) - 70.0).abs() < 0.05);
        assert!((yaw_at(&mut sequence, 4.0) - 120.0).abs() < 0.05);
        // Normalized blend weights at the overlap midpoint.
        sequence.seek(3.0);
        assert!((sequence.clip_blend_weight(clip_a).unwrap() - 0.5).abs() < 0.01);
        assert!((sequence.clip_blend_weight(clip_b).unwrap() - 0.5).abs() < 0.01);
        assert!(sequence.clip_blend_weight(clip_c).is_some());
        sequence.seek(1.0);
        assert!(sequence.clip_blend_weight(clip_a).is_none());
        // Out-of-clip time keeps edge values.
        assert!((sequence.sample_clip_channel(clip_a, 0, -1.0).unwrap() - 0.0).abs() < 1e-4);
        assert!((sequence.sample_clip_channel(clip_a, 0, 9.0).unwrap() - 400.0).abs() < 1e-4);
        // Invalid channels / skeleton clips return None.
        assert!(sequence.sample_clip_channel(clip_a, 9, 1.0).is_none());
        let skeleton_clip = sequence.alloc_id();
        assert!(sequence.key_interp(skeleton_clip, 0).is_none());
    }

    #[test]
    fn skeleton_overlap_reports_dual_clip_pose_blend() {
        let mut sequence = default_sequence();
        let clip0 = sequence.tracks[0].clips[0].id;
        let clip1 = sequence.tracks[0].clips[1].id;
        // Default clip0 0..1.8, clip1 2.2..4.0; moving clip1 to 1.4 makes
        // 1.4..1.8 a 50/50 overlap at t = 1.6.
        sequence.move_clip(clip1, 1.4);
        sequence.seek(1.6);
        let sample = sequence.sample();
        let (actor, weighted) = sample.skeleton.expect("skeleton");
        assert_eq!(actor, 1);
        assert!((weighted - 0.9).abs() < 1e-3, "weighted={weighted}");
        let blend = sample.skeleton_blend.expect("dual clip blend");
        assert_eq!(blend.actor_id, 1);
        assert_eq!(blend.clip_a, clip0);
        assert_eq!(blend.clip_b, clip1);
        assert!((blend.time_a_s - 1.6).abs() < 1e-3);
        assert!((blend.time_b_s - 0.2).abs() < 1e-3);
        assert!((blend.weight_b - 0.5).abs() < 1e-3);

        // Slip clip1 by 0.5 s: source offset wraps to 1.5 s, so the B clock is
        // (1.5 + 0.2) mod 2.0 = 1.7 s while A is unchanged.
        let applied = sequence.slip_clip(clip1, 0.5);
        assert!((applied - 0.5).abs() < 1e-4);
        assert!((sequence.clip_source_in(clip1).unwrap() - 1.5).abs() < 1e-4);
        assert!((sequence.clip_source_in(clip0).unwrap()).abs() < 1e-4);
        sequence.seek(1.6);
        let blend = sequence.sample().skeleton_blend.expect("blend after slip");
        assert!((blend.time_a_s - 1.6).abs() < 1e-3);
        assert!((blend.time_b_s - 1.7).abs() < 1e-3);

        // JSON keeps source_in_s; linear default fade_curve is omitted.
        let json = sequence.to_json().unwrap();
        assert!(json.contains("\"source_in_s\": 1.5"), "{json}");
        assert!(!json.contains("fade_curve"));
        let loaded = AnimationSequence::from_json(&json).unwrap();
        assert!((loaded.clip_source_in(clip1).unwrap() - 1.5).abs() < 1e-4);
        // Non-overlapping playhead reports no blend.
        sequence.seek(0.5);
        assert!(sequence.sample().skeleton_blend.is_none());
        // Out-of-range source offsets are rejected on load.
        let bad = json.replace("\"source_in_s\": 1.5", "\"source_in_s\": 2.5");
        assert!(AnimationSequence::from_json(&bad).is_err());
    }

    #[test]
    fn three_and_four_overlapping_skeleton_clips_blend_with_normalized_pose_weights() {
        let mut sequence = AnimationSequence::empty(8.0);
        let track_id = sequence.alloc_id();
        let a = sequence.alloc_id();
        let b = sequence.alloc_id();
        let c = sequence.alloc_id();
        let clips: Vec<SequenceClip> = [("A", 0.0, 4.0), ("B", 1.0, 4.0), ("C", 2.0, 4.0)]
            .into_iter()
            .zip([a, b, c])
            .map(|((name, start_s, duration_s), id)| SequenceClip {
                id,
                name: name.to_owned(),
                start_s,
                duration_s,
                fade_curve: FadeCurve::Linear,
                kind: ClipKind::Skeleton {
                    actor_id: 1,
                    clip_name: "Clip".to_owned(),
                    source_duration_s: 8.0,
                    source_in_s: 0.0,
                },
            })
            .collect();
        sequence.tracks.push(SequenceTrack {
            id: track_id,
            name: "triple".to_owned(),
            kind: TrackKind::Skeleton,
            actor_id: Some(1),
            clips,
        });
        sequence.seek(3.0);
        let sample = sequence.sample();
        let blend = sample.skeleton_blend.expect("triple pose blend");
        assert_eq!(blend.actor_id, 1);
        assert_eq!(blend.pose_count, 3);
        assert_eq!(blend.active_poses().len(), 3);
        // Raw weights at t=3: A=1/3, B=4/9, C=1/3 -> normalized 0.3 / 0.4 / 0.3.
        assert_eq!(blend.clip_a, b, "dominant clip B first");
        assert_eq!(blend.clip_b, a, "near-tie keeps earlier clip second");
        let poses: Vec<(u64, f32, f32)> = blend
            .active_poses()
            .iter()
            .map(|pose| (pose.clip_id, pose.time_s, pose.weight))
            .collect();
        assert_eq!(poses.len(), 3);
        assert_eq!(poses[0].0, b);
        assert!((poses[0].1 - 2.0).abs() < 1e-4);
        assert!((poses[0].2 - 0.4).abs() < 1e-4, "B weight={}", poses[0].2);
        assert_eq!(poses[1].0, a);
        assert!((poses[1].1 - 3.0).abs() < 1e-4);
        assert!((poses[1].2 - 0.3).abs() < 1e-4, "A weight={}", poses[1].2);
        assert_eq!(poses[2].0, c);
        assert!((poses[2].1 - 1.0).abs() < 1e-4);
        assert!((poses[2].2 - 0.3).abs() < 1e-4, "C weight={}", poses[2].2);
        let weight_sum: f32 = poses.iter().map(|pose| pose.2).sum();
        assert!((weight_sum - 1.0).abs() < 1e-5, "sum={weight_sum}");
        assert!((blend.weight_b - 0.3).abs() < 1e-4);
        assert!((blend.time_b_s - 3.0).abs() < 1e-4);
        assert_eq!(blend.poses[3], SampledSkeletonPose::default());
        let (actor, weighted) = sample.skeleton.expect("weighted skeleton clock");
        assert_eq!(actor, 1);
        assert!((weighted - 2.0).abs() < 1e-3, "weighted={weighted}");

        // Five overlapping clips cap at four poses and renormalize to sum 1.
        let mut five = AnimationSequence::empty(8.0);
        let track_id = five.alloc_id();
        let mut clips = Vec::new();
        for index in 0..5 {
            let id = five.alloc_id();
            clips.push(SequenceClip {
                id,
                name: format!("P{index}"),
                start_s: 0.0,
                duration_s: 8.0,
                fade_curve: FadeCurve::Linear,
                kind: ClipKind::Skeleton {
                    actor_id: 1,
                    clip_name: format!("Clip{index}"),
                    source_duration_s: 8.0,
                    source_in_s: 0.0,
                },
            });
        }
        five.tracks.push(SequenceTrack {
            id: track_id,
            name: "five".to_owned(),
            kind: TrackKind::Skeleton,
            actor_id: Some(1),
            clips,
        });
        five.seek(5.0);
        let capped = five.sample().skeleton_blend.expect("capped blend");
        assert_eq!(capped.pose_count, MAX_SKELETON_BLEND_POSES);
        assert_eq!(capped.active_poses().len(), 4);
        let sum: f32 = capped.active_poses().iter().map(|pose| pose.weight).sum();
        assert!((sum - 1.0).abs() < 1e-5, "capped sum={sum}");
        let mut previous_weight = f32::INFINITY;
        for pose in capped.active_poses() {
            assert!(
                pose.weight > 0.0 && pose.weight <= previous_weight + 1e-6,
                "pose={pose:?}"
            );
            previous_weight = pose.weight;
            assert!((pose.time_s - 5.0).abs() < 1e-4, "pose={pose:?}");
        }
    }

    #[test]
    fn nonlinear_crossfade_curves_reshape_overlap_weights() {
        let mut sequence = default_sequence();
        let clip_a = sequence.alloc_id();
        let clip_b = sequence.alloc_id();
        let track_id = sequence.alloc_id();
        let key = |time_s: f32, x: f32| TransformKey {
            time_s,
            position_mm: [x, 1600.0, -6800.0],
            yaw_deg: 0.0,
            scale: 1.0,
            ..Default::default()
        };
        sequence.tracks.push(SequenceTrack {
            id: track_id,
            name: "curve blend".to_owned(),
            kind: TrackKind::Transform,
            actor_id: Some(99),
            clips: vec![
                SequenceClip {
                    id: clip_a,
                    name: "A".to_owned(),
                    start_s: 0.0,
                    duration_s: 4.0,
                    fade_curve: FadeCurve::Linear,
                    kind: ClipKind::Transform {
                        actor_id: 99,
                        keys: vec![key(0.0, 0.0), key(4.0, 400.0)],
                    },
                },
                SequenceClip {
                    id: clip_b,
                    name: "B".to_owned(),
                    start_s: 2.0,
                    duration_s: 4.0,
                    fade_curve: FadeCurve::Linear,
                    kind: ClipKind::Transform {
                        actor_id: 99,
                        keys: vec![key(0.0, 1000.0), key(4.0, 1400.0)],
                    },
                },
            ],
        });
        let x_at = |sequence: &mut AnimationSequence, t: f32| -> f32 {
            sequence.seek(t);
            sequence
                .sample()
                .transforms
                .iter()
                .find(|transform| transform.actor_id == 99)
                .expect("actor 99 transform")
                .position_mm[0]
        };
        assert!(sequence.clip_overlaps(clip_a));
        assert!(sequence.clip_overlaps(clip_b));
        assert_eq!(sequence.clip_fade_target(clip_a), Some(clip_b));
        assert_eq!(sequence.clip_fade_target(clip_b), Some(clip_b));

        // At t = 2.5 the overlap progress is u = 0.25: A = 250, B = 1050.
        let linear_x = x_at(&mut sequence, 2.5);
        assert!((linear_x - 450.0).abs() < 0.05, "linear_x={linear_x}");
        // The outgoing clip's own curve does not own the transition.
        assert!(sequence.set_clip_fade_curve(clip_a, FadeCurve::EaseIn));
        assert!((x_at(&mut sequence, 2.5) - linear_x).abs() < 0.05);

        assert_eq!(
            sequence.cycle_clip_fade_curve(clip_b),
            Some(FadeCurve::Smooth)
        );
        let smooth_x = x_at(&mut sequence, 2.5);
        assert!(sequence.set_clip_fade_curve(clip_b, FadeCurve::EaseIn));
        let ease_in_x = x_at(&mut sequence, 2.5);
        assert!(sequence.set_clip_fade_curve(clip_b, FadeCurve::EaseOut));
        let ease_out_x = x_at(&mut sequence, 2.5);
        assert!(
            ease_in_x < smooth_x && smooth_x < linear_x && linear_x < ease_out_x,
            "ease_in={ease_in_x} smooth={smooth_x} linear={linear_x} ease_out={ease_out_x}"
        );
        assert!(
            (sequence
                .sample()
                .transforms
                .iter()
                .find(|t| t.actor_id == 99)
                .unwrap()
                .position_mm[0]
                - ease_out_x)
                .abs()
                < 0.05
        );
        // Ease-in holds the outgoing clip longer: B share = 0.25² / (0.25² + 0.75²) = 0.1.
        sequence.seek(2.5);
        sequence.set_clip_fade_curve(clip_b, FadeCurve::EaseIn);
        let weight_b = sequence.clip_blend_weight(clip_b).expect("blend weight");
        let weight_a = sequence.clip_blend_weight(clip_a).expect("blend weight");
        assert!((weight_a + weight_b - 1.0).abs() < 1e-4);
        assert!((weight_b - 0.1).abs() < 1e-3, "weight_b={weight_b}");
        assert!((weight_b - 0.1).abs() < 1e-3);
        // Cycle order and JSON persistence (only non-linear curves serialize).
        assert_eq!(
            sequence.cycle_clip_fade_curve(clip_b),
            Some(FadeCurve::EaseOut)
        );
        assert_eq!(
            sequence.cycle_clip_fade_curve(clip_b),
            Some(FadeCurve::Linear)
        );
        assert!(sequence.set_clip_fade_curve(clip_b, FadeCurve::Smooth));
        assert!(sequence.set_clip_fade_curve(clip_a, FadeCurve::Linear));
        let json = sequence.to_json().unwrap();
        assert!(json.contains("\"fade_curve\": \"smooth\""), "{json}");
        let loaded = AnimationSequence::from_json(&json).unwrap();
        assert_eq!(loaded.clip_fade_curve(clip_b), Some(FadeCurve::Smooth));
        assert_eq!(loaded.clip_fade_curve(clip_a), Some(FadeCurve::Linear));
        assert!(sequence.set_clip_fade_curve(clip_b, FadeCurve::Linear));
        assert!(!sequence.to_json().unwrap().contains("fade_curve"));
        assert!(!sequence.set_clip_fade_curve(9999, FadeCurve::Smooth));
    }

    #[test]
    fn ripple_roll_and_slip_edits_keep_content_and_bounds() {
        let mut sequence = default_sequence();
        let clip0 = sequence.tracks[0].clips[0].id;
        // Ripple shrink clip0 1.8 -> 1.0 s, pulling later skeleton clips left by 0.8 s.
        let delta = sequence.ripple_trim_clip_end(clip0, 1.0);
        assert!((delta + 0.8).abs() < 1e-4, "delta={delta}");
        let sk = &sequence.tracks[0].clips;
        assert!((sk[0].duration_s - 1.0).abs() < 1e-4);
        assert!((sk[1].start_s - 1.4).abs() < 1e-4);
        assert!((sk[2].start_s - 3.6).abs() < 1e-4);
        // Growing clip0 is capped by its 2.0 s source duration.
        let delta = sequence.ripple_trim_clip_end(clip0, 99.0);
        assert!((delta - 1.0).abs() < 1e-4, "delta={delta}");
        let sk = &sequence.tracks[0].clips;
        assert!((sk[0].duration_s - 2.0).abs() < 1e-4);
        assert!((sk[1].start_s - 2.4).abs() < 1e-4);
        assert!((sk[2].start_s - 4.6).abs() < 1e-4);

        // Ripple on the transform track with a late follower: shrink then grow
        // until the follower's end hits the timeline end (8.0 s).
        let transform_clip = sequence.tracks[1].clips[0].id;
        let follower_id = sequence.alloc_id();
        let follower = SequenceClip {
            id: follower_id,
            name: "尾部".to_owned(),
            start_s: 5.8,
            duration_s: 1.8,
            fade_curve: FadeCurve::Linear,
            kind: ClipKind::Transform {
                actor_id: 1,
                keys: vec![
                    TransformKey {
                        time_s: 0.0,
                        position_mm: [0.0, 1600.0, -6800.0],
                        yaw_deg: 0.0,
                        scale: 1.5,
                        ..Default::default()
                    },
                    TransformKey {
                        time_s: 1.8,
                        position_mm: [100.0, 1600.0, -6800.0],
                        yaw_deg: 0.0,
                        scale: 1.5,
                        ..Default::default()
                    },
                ],
            },
        };
        sequence.tracks[1].clips.push(follower);
        let delta = sequence.ripple_trim_clip_end(transform_clip, 3.4);
        assert!((delta + 2.2).abs() < 1e-4, "shrink delta={delta}");
        assert!((sequence.tracks[1].clips[1].start_s - 3.6).abs() < 1e-4);
        // Transform keys beyond the new 3.0 s duration are dropped and a
        // boundary key at 3.0 s keeps the clip valid JSON.
        assert!(
            sequence.tracks[1].clips[0]
                .kind
                .key_times()
                .iter()
                .all(|time| *time <= 3.0 + 1e-3)
        );
        assert!(sequence.tracks[1].clips[0].kind.key_times().contains(&3.0));
        let delta = sequence.ripple_trim_clip_end(transform_clip, 99.0);
        assert!((delta - 2.6).abs() < 1e-4, "grow delta={delta}");
        assert!((sequence.tracks[1].clips[0].duration_s - 5.6).abs() < 1e-4);
        assert!((sequence.tracks[1].clips[1].end_s() - 8.0).abs() < 1e-4);
        assert!(AnimationSequence::from_json(&sequence.to_json().unwrap()).is_ok());

        // Roll: two abutting skeleton clips roll the cut while the right clip's
        // source content stays aligned in timeline time.
        let mut roll = default_sequence();
        let left_id = roll.tracks[0].clips[0].id;
        let right_id = roll.tracks[0].clips[1].id;
        roll.move_clip(right_id, 1.8);
        roll.seek(2.5);
        let before = roll.sample().skeleton.unwrap().1;
        assert!((before - 0.7).abs() < 1e-3);
        let applied = roll.roll_cut(left_id, right_id, 0.2);
        assert!((applied - 0.2).abs() < 1e-4, "applied={applied}");
        let clips = &roll.tracks[0].clips;
        assert!((clips[0].duration_s - 2.0).abs() < 1e-4);
        assert!((clips[1].start_s - 2.0).abs() < 1e-4);
        assert!((clips[1].duration_s - 1.6).abs() < 1e-4);
        assert!((roll.clip_source_in(right_id).unwrap() - 0.2).abs() < 1e-4);
        roll.seek(2.5);
        let after = roll.sample().skeleton.unwrap().1;
        assert!(
            (after - before).abs() < 1e-3,
            "roll keeps right content: before={before} after={after}"
        );
        // Roll left by 0.5 s (source offset wraps) and verify continuity again.
        let applied = roll.roll_cut(left_id, right_id, -0.5);
        assert!((applied + 0.5).abs() < 1e-4, "applied={applied}");
        let clips = &roll.tracks[0].clips;
        assert!((clips[0].duration_s - 1.5).abs() < 1e-4);
        assert!((clips[1].start_s - 1.5).abs() < 1e-4);
        assert!((clips[1].duration_s - 2.1).abs() < 1e-4);
        assert!((roll.clip_source_in(right_id).unwrap() - 1.7).abs() < 1e-4);
        roll.seek(2.5);
        let after_left = roll.sample().skeleton.unwrap().1;
        assert!((after_left - before).abs() < 1e-3);
        // Overshoot is clamped by the left clip's 2.0 s source duration.
        let applied = roll.roll_cut(left_id, right_id, 5.0);
        assert!((applied - 0.5).abs() < 1e-4, "clamped applied={applied}");
        assert!((roll.tracks[0].clips[0].duration_s - 2.0).abs() < 1e-4);
        // Non-abutting clips cannot roll.
        assert!(
            roll.roll_cut(right_id, roll.tracks[0].clips[2].id, 0.1)
                .abs()
                < 1e-6
        );
        assert!(AnimationSequence::from_json(&roll.to_json().unwrap()).is_ok());

        // Roll on abutting keyframe clips re-bases the right clip's keys and
        // keeps the sampled content continuous across the moved cut.
        let mut kf = AnimationSequence::empty(8.0);
        let clip_a = kf.alloc_id();
        let clip_b = kf.alloc_id();
        let track_id = kf.alloc_id();
        let key = |time_s: f32, x: f32| TransformKey {
            time_s,
            position_mm: [x, 1600.0, -6800.0],
            yaw_deg: 0.0,
            scale: 1.0,
            ..Default::default()
        };
        kf.tracks.push(SequenceTrack {
            id: track_id,
            name: "roll keys".to_owned(),
            kind: TrackKind::Transform,
            actor_id: Some(1),
            clips: vec![
                SequenceClip {
                    id: clip_a,
                    name: "A".to_owned(),
                    start_s: 0.0,
                    duration_s: 2.0,
                    fade_curve: FadeCurve::Linear,
                    kind: ClipKind::Transform {
                        actor_id: 1,
                        keys: vec![key(0.0, 0.0), key(2.0, 200.0)],
                    },
                },
                SequenceClip {
                    id: clip_b,
                    name: "B".to_owned(),
                    start_s: 2.0,
                    duration_s: 2.0,
                    fade_curve: FadeCurve::Linear,
                    kind: ClipKind::Transform {
                        actor_id: 1,
                        keys: vec![key(0.0, 300.0), key(2.0, 500.0)],
                    },
                },
            ],
        });
        let x_at = |sequence: &mut AnimationSequence, t: f32| -> f32 {
            sequence.seek(t);
            sequence.sample().transforms[0].position_mm[0]
        };
        let a_before = x_at(&mut kf, 1.5);
        let b_before = x_at(&mut kf, 3.0);
        assert!((a_before - 150.0).abs() < 0.05);
        assert!((b_before - 400.0).abs() < 0.05);
        let applied = kf.roll_cut(clip_a, clip_b, 0.5);
        assert!((applied - 0.5).abs() < 1e-4, "applied={applied}");
        assert!((kf.tracks[0].clips[0].duration_s - 2.5).abs() < 1e-4);
        assert!((kf.tracks[0].clips[1].start_s - 2.5).abs() < 1e-4);
        assert!((kf.tracks[0].clips[1].duration_s - 1.5).abs() < 1e-4);
        let times = kf.tracks[0].clips[1].kind.key_times();
        assert_eq!(times.len(), 2);
        assert!((times[0] - 0.0).abs() < 1e-4);
        assert!((times[1] - 1.5).abs() < 1e-4);
        // A's earlier content is untouched; the extended tail holds its end
        // key value, and B's content stays aligned in timeline time.
        assert!((x_at(&mut kf, 1.5) - a_before).abs() < 0.1);
        assert!((x_at(&mut kf, 2.4) - 200.0).abs() < 0.1);
        let b_after = x_at(&mut kf, 3.0);
        assert!(
            (b_after - b_before).abs() < 0.1,
            "B before={b_before} after={b_after}"
        );
        assert!(AnimationSequence::from_json(&kf.to_json().unwrap()).is_ok());

        // Slip on a trimmed keyframe clip shifts keys into available headroom;
        // the default full-span transform clip has no headroom.
        let transform_clip = kf.tracks[0].clips[0].id;
        assert_eq!(kf.slip_clip(transform_clip, 0.5), 0.0);
        let mut slip_seq = AnimationSequence::empty(6.0);
        let slip_id = slip_seq.alloc_id();
        let slip_track = slip_seq.alloc_id();
        slip_seq.tracks.push(SequenceTrack {
            id: slip_track,
            name: "slip".to_owned(),
            kind: TrackKind::Transform,
            actor_id: Some(1),
            clips: vec![SequenceClip {
                id: slip_id,
                name: "slip keys".to_owned(),
                start_s: 0.0,
                duration_s: 4.0,
                fade_curve: FadeCurve::Linear,
                kind: ClipKind::Transform {
                    actor_id: 1,
                    keys: vec![key(0.0, 0.0), key(1.0, 100.0), key(2.0, 200.0)],
                },
            }],
        });
        let applied = slip_seq.slip_clip(slip_id, 0.5);
        assert!((applied - 0.5).abs() < 1e-4, "applied={applied}");
        let times = slip_seq.tracks[0].clips[0].kind.key_times();
        assert_eq!(times.len(), 4);
        assert!((times[0] - 0.0).abs() < 1e-4);
        assert!((times[1] - 0.5).abs() < 1e-4);
        assert!((times[2] - 1.5).abs() < 1e-4);
        assert!((times[3] - 2.5).abs() < 1e-4);
        slip_seq.seek(1.0);
        let shifted = slip_seq.sample().transforms[0].position_mm[0];
        assert!((shifted - 50.0).abs() < 0.05, "shifted={shifted}");
        // Huge slip is clamped by the headroom (last key at 2.5 -> 4.0).
        let applied = slip_seq.slip_clip(slip_id, 99.0);
        assert!((applied - 1.5).abs() < 1e-4, "clamped slip={applied}");
        assert!(
            slip_seq.tracks[0].clips[0]
                .kind
                .key_times()
                .iter()
                .all(|t| *t <= 4.0 + 1e-4)
        );
        assert!(AnimationSequence::from_json(&slip_seq.to_json().unwrap()).is_ok());
    }

    #[test]
    fn auto_clamped_keys_do_not_overshoot_and_templates_shape_the_curve() {
        let mut sequence = AnimationSequence::empty(8.0);
        let clip_id = sequence.alloc_id();
        let track_id = sequence.alloc_id();
        let key = |time_s: f32, x: f32| TransformKey {
            time_s,
            position_mm: [x, 1600.0, -6800.0],
            yaw_deg: 0.0,
            scale: 1.0,
            ..Default::default()
        };
        sequence.tracks.push(SequenceTrack {
            id: track_id,
            name: "curves".to_owned(),
            kind: TrackKind::Transform,
            actor_id: Some(1),
            clips: vec![SequenceClip {
                id: clip_id,
                name: "curve clip".to_owned(),
                start_s: 0.0,
                duration_s: 4.0,
                fade_curve: FadeCurve::Linear,
                kind: ClipKind::Transform {
                    actor_id: 1,
                    keys: vec![
                        key(0.0, 0.0),
                        key(1.0, 100.0),
                        key(2.0, 100.0),
                        key(3.0, 0.0),
                    ],
                },
            }],
        });
        let sample_x = |sequence: &AnimationSequence, t: f32| -> f32 {
            sequence
                .sample_clip_channel(clip_id, 0, t)
                .expect("channel")
        };
        // AutoClamped template: flat slopes at the plateau and endpoints so the
        // curve stays inside [0, 100] everywhere.
        assert_eq!(
            sequence.apply_curve_template(clip_id, 0, &[], CurveTemplate::AutoClamped),
            4
        );
        for index in 0..4 {
            assert_eq!(
                sequence.key_interp(clip_id, index),
                Some(KeyInterp::AutoClamped)
            );
        }
        let mut min = f32::INFINITY;
        let mut max = f32::NEG_INFINITY;
        for step in 0..=300 {
            let value = sample_x(&sequence, step as f32 / 100.0);
            min = min.min(value);
            max = max.max(value);
        }
        assert!(min >= -1.0e-3, "no undershoot: min={min}");
        assert!(max <= 100.0 + 1.0e-3, "no overshoot: max={max}");
        assert!((sample_x(&sequence, 0.5) - 50.0).abs() < 1.0e-2);
        assert!((sample_x(&sequence, 1.5) - 100.0).abs() < 1.0e-3);
        // Derived handles: flat at the local extremum, sloping on monotone runs.
        let flat = sequence.auto_clamped_handle(clip_id, 1, 0, true).unwrap();
        assert!(flat.0 > 0.0 && flat.1.abs() < 1.0e-5);
        let mut rising = sequence.clone();
        assert!(rising.set_key_channel_value(clip_id, 2, 0, 200.0));
        let slope = rising.auto_clamped_handle(clip_id, 1, 0, false).unwrap();
        assert!(slope.0 > 0.0 && slope.1 < 0.0);
        let slope_out = rising.auto_clamped_handle(clip_id, 1, 0, true).unwrap();
        assert!(slope_out.0 > 0.0 && slope_out.1 > 0.0);
        assert!(
            rising
                .auto_clamped_handle(clip_id, 0, 0, true)
                .unwrap()
                .1
                .abs()
                < 1.0e-5
        );

        // Bounce template: bezier handles overshoot the 100 target before
        // settling back down; EaseOut settles monotonically into it.
        assert_eq!(
            sequence.apply_curve_template(clip_id, 0, &[], CurveTemplate::Bounce),
            4
        );
        assert_eq!(sequence.key_interp(clip_id, 0), Some(KeyInterp::Bezier));
        let bounce_peak = (0..=100)
            .map(|step| sample_x(&sequence, step as f32 * 0.01))
            .fold(f32::NEG_INFINITY, f32::max);
        assert!(bounce_peak > 115.0, "bounce overshoots: {bounce_peak}");
        let stored_handle = sequence.key_handle(clip_id, 0, 0).unwrap();
        assert!(stored_handle[2] > 0.0 && stored_handle[3] > 100.0);
        assert_eq!(
            sequence.apply_curve_template(clip_id, 0, &[0, 1], CurveTemplate::EaseOut),
            2
        );
        assert_eq!(sequence.key_interp(clip_id, 0), Some(KeyInterp::Bezier));
        assert_eq!(
            sequence.key_interp(clip_id, 3),
            Some(KeyInterp::Bezier),
            "Bounce previously set key 3; EaseOut only retargeted 0 and 1"
        );
        let ease_out_handle = sequence.key_handle(clip_id, 0, 0).unwrap();
        assert!(ease_out_handle[3] > 0.0 && ease_out_handle[3] < 100.0);
        assert!((ease_out_handle[3] - 85.0).abs() < 0.5);
        let mut ease_max = f32::NEG_INFINITY;
        for step in 0..=100 {
            ease_max = ease_max.max(sample_x(&sequence, step as f32 * 0.01));
        }
        assert!(
            ease_max <= 100.0 + 0.5,
            "ease-out stays near target: {ease_max}"
        );
        // Linear / stepped / smooth templates write interpolation + clear handles.
        assert_eq!(
            sequence.apply_curve_template(clip_id, 0, &[], CurveTemplate::Stepped),
            4
        );
        assert_eq!(sequence.key_interp(clip_id, 2), Some(KeyInterp::Stepped));
        assert_eq!(
            sequence.key_handle(clip_id, 0, 0),
            Some([0.0, 0.0, 0.0, 0.0])
        );
        assert_eq!(
            sequence.apply_curve_template(clip_id, 0, &[], CurveTemplate::Linear),
            4
        );
        assert!((sample_x(&sequence, 0.25) - 25.0).abs() < 1.0e-2);
        assert_eq!(
            sequence.apply_curve_template(clip_id, 0, &[], CurveTemplate::Smooth),
            4
        );
        assert_eq!(sequence.key_interp(clip_id, 0), Some(KeyInterp::Ease));
        assert!(AnimationSequence::from_json(&sequence.to_json().unwrap()).is_ok());
    }

    #[test]
    fn audio_waveform_track_adds_edits_splits_and_roundtrips() {
        let mut sequence = default_sequence();
        assert_eq!(sequence.add_audio_clip("", 1.0, 0.0), None);
        assert_eq!(sequence.add_audio_clip("zero", 0.0, 0.0), None);
        assert_eq!(sequence.add_audio_clip("nan", f32::NAN, 0.0), None);
        let hum = sequence
            .add_audio_clip("sentinel_hum", 1.0, 0.26)
            .expect("audio clip");
        let audio_track = sequence
            .tracks
            .iter()
            .find(|track| track.kind == TrackKind::Audio)
            .expect("audio track created");
        assert_eq!(audio_track.clips.len(), 1);
        let clip = &audio_track.clips[0];
        assert!((clip.start_s - 0.25).abs() < 1.0e-4, "start snaps to 0.05");
        assert!((clip.duration_s - 1.0).abs() < 1.0e-4);
        assert_eq!(clip.name, "sentinel_hum");
        assert_eq!(sequence.clip_source_in(hum), Some(0.0));
        assert!(!sequence.upsert_transform_key(hum, TransformKey::default()));
        let win = sequence
            .add_audio_clip("win", 1.5, 1.25)
            .expect("second audio clip");
        let audio_track = sequence
            .tracks
            .iter()
            .find(|track| track.kind == TrackKind::Audio)
            .unwrap();
        assert_eq!(audio_track.clips.len(), 2, "clips share one audio track");
        assert!(audio_track.clips[0].start_s < audio_track.clips[1].start_s);
        // Source slip shifts the waveform phase and wraps around the source.
        assert!((sequence.slip_clip(hum, 0.3) - 0.3).abs() < 1.0e-4);
        assert!((sequence.clip_source_in(hum).unwrap() - 0.7).abs() < 1.0e-4);
        // Split at playhead keeps source continuity into the right half.
        sequence.select_clip(Some(hum));
        sequence.seek(0.75);
        assert!(sequence.split_selected_clip_at_playhead());
        let right_id = sequence.selected_clip.unwrap();
        assert_ne!(right_id, hum);
        let right = sequence
            .tracks
            .iter()
            .flat_map(|track| track.clips.iter())
            .find(|clip| clip.id == right_id)
            .unwrap();
        assert!((right.start_s - 0.75).abs() < 1.0e-4);
        assert!((right.duration_s - 0.5).abs() < 1.0e-4);
        let right_in = sequence.clip_source_in(right_id).unwrap();
        assert!(
            (right_in - 0.2).abs() < 1.0e-4,
            "right source_in={right_in}"
        );
        assert!(matches!(right.kind, ClipKind::Audio { .. }));
        let json = sequence.to_json().unwrap();
        assert!(json.contains("\"type\": \"audio\""));
        let loaded = AnimationSequence::from_json(&json).expect("audio roundtrip");
        let loaded_track = loaded
            .tracks
            .iter()
            .find(|track| track.kind == TrackKind::Audio)
            .unwrap();
        assert_eq!(loaded_track.clips.len(), 3);
        // Oversized source clamps to the timeline duration and start to 0.
        let mut clamped = default_sequence();
        let big = clamped.add_audio_clip("huge", 99.0, 5.0).unwrap();
        let big_clip = clamped
            .tracks
            .iter()
            .flat_map(|track| track.clips.iter())
            .find(|clip| clip.id == big)
            .unwrap();
        assert!((big_clip.duration_s - clamped.duration_s).abs() < 1.0e-4);
        assert!(big_clip.start_s.abs() < 1.0e-4);
        // Track/clip kind mismatch is rejected by strict validation.
        let broken = json.replace("\"type\": \"audio\"", "\"type\": \"camera\"");
        assert!(AnimationSequence::from_json(&broken).is_err());
        // win clip stays intact and triggers no transform/camera sample changes.
        let _ = win;
        // A ninth track is rejected (schema allows at most 8 tracks).
        let mut full = AnimationSequence::empty(8.0);
        for index in 0..8 {
            let track_id = full.alloc_id();
            let clip_id = full.alloc_id();
            full.tracks.push(SequenceTrack {
                id: track_id,
                name: format!("cam {index}"),
                kind: TrackKind::Camera,
                actor_id: Some(1),
                clips: vec![SequenceClip {
                    id: clip_id,
                    name: format!("cam {index}"),
                    start_s: 0.0,
                    duration_s: 1.0,
                    fade_curve: FadeCurve::Linear,
                    kind: ClipKind::Camera {
                        keys: vec![CameraKey::default()],
                    },
                }],
            });
        }
        assert_eq!(full.tracks.len(), 8);
        assert_eq!(full.add_audio_clip("sentinel_hum", 1.0, 0.0), None);
        assert!(AnimationSequence::from_json(&full.to_json().unwrap()).is_ok());
    }

    #[test]
    fn video_filmstrip_track_adds_edits_splits_and_roundtrips() {
        let mut sequence = default_sequence();
        sequence.seek(0.9);
        let before = sequence.sample();
        assert_eq!(sequence.add_video_clip("", 1.0, 0.0), None);
        assert_eq!(sequence.add_video_clip("zero", 0.0, 0.0), None);
        assert_eq!(sequence.add_video_clip("nan", f32::NAN, 0.0), None);
        let scan = sequence
            .add_video_clip("sentinel_scan", 2.0, 0.26)
            .expect("video clip");
        let video_track = sequence
            .tracks
            .iter()
            .find(|track| track.kind == TrackKind::Video)
            .expect("video track created");
        assert_eq!(video_track.name, "视频 · Video");
        assert_eq!(video_track.clips.len(), 1);
        let clip = &video_track.clips[0];
        assert!((clip.start_s - 0.25).abs() < 1.0e-4);
        assert!((clip.duration_s - 2.0).abs() < 1.0e-4);
        assert_eq!(clip.name, "sentinel_scan");
        assert_eq!(sequence.clip_source_in(scan), Some(0.0));
        assert!(!sequence.upsert_transform_key(scan, TransformKey::default()));
        // Sampling ignores video tracks entirely.
        let after = sequence.sample();
        assert_eq!(before, after);
        // A second asset shares the video track in start order.
        let orbit = sequence
            .add_video_clip("orbit", 1.0, 2.5)
            .expect("second video clip");
        let video_track = sequence
            .tracks
            .iter()
            .find(|track| track.kind == TrackKind::Video)
            .unwrap();
        assert_eq!(video_track.clips.len(), 2);
        assert!(video_track.clips[0].start_s < video_track.clips[1].start_s);
        // Slip shifts the source offset (cycles around the source duration).
        assert!((sequence.slip_clip(scan, 0.5) - 0.5).abs() < 1.0e-4);
        assert!((sequence.clip_source_in(scan).unwrap() - 1.5).abs() < 1.0e-4);
        // Roll cut with the abutting neighbour shifts the right clip source.
        sequence.trim_clip_end(scan, 1.75);
        sequence.move_clip(orbit, 1.75);
        let roll = sequence.roll_cut(scan, orbit, 0.25);
        assert!((roll - 0.25).abs() < 1.0e-4, "roll={roll}");
        assert!((sequence.clip_source_in(orbit).unwrap() - 0.25).abs() < 1.0e-4);
        // Split at the playhead keeps source continuity into the right half.
        sequence.select_clip(Some(scan));
        let split_at = sequence
            .tracks
            .iter()
            .find(|t| t.kind == TrackKind::Video)
            .unwrap()
            .clips[0]
            .start_s
            + 1.0;
        sequence.seek(split_at);
        assert!(sequence.split_selected_clip_at_playhead());
        let right_id = sequence.selected_clip.unwrap();
        assert_ne!(right_id, scan);
        let right = sequence
            .tracks
            .iter()
            .flat_map(|track| track.clips.iter())
            .find(|clip| clip.id == right_id)
            .unwrap();
        assert!((right.start_s - split_at).abs() < 1.0e-4);
        assert!(matches!(right.kind, ClipKind::Video { .. }));
        let json = sequence.to_json().unwrap();
        assert!(json.contains("\"type\": \"video\""), "{json}");
        let loaded = AnimationSequence::from_json(&json).expect("video roundtrip");
        let loaded_track = loaded
            .tracks
            .iter()
            .find(|track| track.kind == TrackKind::Video)
            .unwrap();
        assert_eq!(loaded_track.clips.len(), 3);
        assert!(sequence.ripple_delete_clip(right_id));
        assert_eq!(
            sequence
                .tracks
                .iter()
                .find(|track| track.kind == TrackKind::Video)
                .unwrap()
                .clips
                .len(),
            2
        );
        // Track/clip kind mismatch is rejected by strict validation.
        let broken = json.replace("\"type\": \"video\"", "\"type\": \"audio\"");
        assert!(AnimationSequence::from_json(&broken).is_err());
        // Oversized source clamps to timeline duration and start to 0.
        let mut clamped = default_sequence();
        let big = clamped.add_video_clip("huge", 99.0, 5.0).unwrap();
        let big_clip = clamped
            .tracks
            .iter()
            .flat_map(|track| track.clips.iter())
            .find(|clip| clip.id == big)
            .unwrap();
        assert!((big_clip.duration_s - clamped.duration_s).abs() < 1.0e-4);
        assert!(big_clip.start_s.abs() < 1.0e-4);
        // Track limit: a ninth track is rejected.
        let mut full = AnimationSequence::empty(8.0);
        for index in 0..8 {
            let track_id = full.alloc_id();
            let clip_id = full.alloc_id();
            full.tracks.push(SequenceTrack {
                id: track_id,
                name: format!("cam {index}"),
                kind: TrackKind::Camera,
                actor_id: Some(1),
                clips: vec![SequenceClip {
                    id: clip_id,
                    name: format!("cam {index}"),
                    start_s: 0.0,
                    duration_s: 1.0,
                    fade_curve: FadeCurve::Linear,
                    kind: ClipKind::Camera {
                        keys: vec![CameraKey::default()],
                    },
                }],
            });
        }
        assert_eq!(full.add_video_clip("sentinel_scan", 2.0, 0.0), None);
    }

    #[test]
    fn cross_track_ripple_delete_and_slide_keep_tracks_in_sync() {
        let make = |timeline_duration: f32| {
            let mut seq = AnimationSequence::empty(timeline_duration);
            let sk_track = seq.alloc_id();
            let sk_a = seq.alloc_id();
            let sk_b = seq.alloc_id();
            let tr_track = seq.alloc_id();
            let tr_early = seq.alloc_id();
            let tr_late = seq.alloc_id();
            let cam_track = seq.alloc_id();
            let cam_mid = seq.alloc_id();
            let key = |time_s: f32, x: f32| TransformKey {
                time_s,
                position_mm: [x, 1600.0, -6800.0],
                yaw_deg: 0.0,
                scale: 1.0,
                ..Default::default()
            };
            seq.tracks.push(SequenceTrack {
                id: sk_track,
                name: "sk".to_owned(),
                kind: TrackKind::Skeleton,
                actor_id: Some(1),
                clips: vec![
                    SequenceClip {
                        id: sk_a,
                        name: "A".to_owned(),
                        start_s: 0.0,
                        duration_s: 1.2,
                        fade_curve: FadeCurve::Linear,
                        kind: ClipKind::Skeleton {
                            actor_id: 1,
                            clip_name: "SentinelSway".to_owned(),
                            source_duration_s: 2.0,
                            source_in_s: 0.0,
                        },
                    },
                    SequenceClip {
                        id: sk_b,
                        name: "B".to_owned(),
                        start_s: 1.2,
                        duration_s: 0.8,
                        fade_curve: FadeCurve::Linear,
                        kind: ClipKind::Skeleton {
                            actor_id: 1,
                            clip_name: "SentinelSway".to_owned(),
                            source_duration_s: 2.0,
                            source_in_s: 0.0,
                        },
                    },
                ],
            });
            seq.tracks.push(SequenceTrack {
                id: tr_track,
                name: "tr".to_owned(),
                kind: TrackKind::Transform,
                actor_id: Some(2),
                clips: vec![
                    SequenceClip {
                        id: tr_early,
                        name: "early".to_owned(),
                        start_s: 0.0,
                        duration_s: 0.6,
                        fade_curve: FadeCurve::Linear,
                        kind: ClipKind::Transform {
                            actor_id: 2,
                            keys: vec![key(0.0, 0.0), key(0.6, 60.0)],
                        },
                    },
                    SequenceClip {
                        id: tr_late,
                        name: "late".to_owned(),
                        start_s: 1.5,
                        duration_s: 1.5,
                        fade_curve: FadeCurve::Linear,
                        kind: ClipKind::Transform {
                            actor_id: 2,
                            keys: vec![key(0.0, 100.0), key(1.5, 250.0)],
                        },
                    },
                ],
            });
            seq.tracks.push(SequenceTrack {
                id: cam_track,
                name: "cam".to_owned(),
                kind: TrackKind::Camera,
                actor_id: Some(1),
                clips: vec![SequenceClip {
                    id: cam_mid,
                    name: "cam".to_owned(),
                    start_s: 1.2,
                    duration_s: 0.2,
                    fade_curve: FadeCurve::Linear,
                    kind: ClipKind::Camera {
                        keys: vec![CameraKey::default()],
                    },
                }],
            });
            (seq, sk_a, sk_b, tr_early, tr_late, cam_mid)
        };
        let find_clip = |seq: &AnimationSequence, id: u64| -> SequenceClip {
            seq.tracks
                .iter()
                .flat_map(|track| track.clips.iter())
                .find(|clip| clip.id == id)
                .cloned()
                .unwrap()
        };

        // Cross-track ripple growth: B (same track) and the later transform
        // clip shift; clips starting before the edited clip's old end stay.
        let (mut seq, sk_a, sk_b, tr_early, tr_late, cam_mid) = make(8.0);
        let delta = seq.ripple_trim_clip_all_tracks(sk_a, 1.7);
        assert!((delta - 0.5).abs() < 1.0e-4, "delta={delta}");
        assert!((find_clip(&seq, sk_a).duration_s - 1.7).abs() < 1.0e-4);
        assert!((find_clip(&seq, sk_b).start_s - 1.7).abs() < 1.0e-4);
        assert!((find_clip(&seq, tr_late).start_s - 2.0).abs() < 1.0e-4);
        assert!((find_clip(&seq, tr_early).start_s).abs() < 1.0e-4);
        assert!((find_clip(&seq, cam_mid).start_s - 1.7).abs() < 1.0e-4);
        // Skeleton growth is capped by its source cycle (2.0 s).
        let capped = seq.ripple_trim_clip_all_tracks(sk_a, 9.0);
        assert!(
            (capped - 0.3).abs() < 1.0e-4,
            "source capped delta={capped}"
        );
        assert!((find_clip(&seq, sk_a).duration_s - 2.0).abs() < 1.0e-4);
        assert!((find_clip(&seq, sk_b).start_s - 2.0).abs() < 1.0e-4);
        assert!((find_clip(&seq, tr_late).start_s - 2.3).abs() < 1.0e-4);
        assert!(AnimationSequence::from_json(&seq.to_json().unwrap()).is_ok());

        // Timeline bound: follower end clamps growth so nobody leaves 8.0 s.
        let (mut seq, sk_a, sk_b, _, tr_late, _) = make(8.0);
        if let Some(clip) = seq
            .tracks
            .iter_mut()
            .flat_map(|track| track.clips.iter_mut())
            .find(|clip| clip.id == tr_late)
        {
            clip.duration_s = 6.3;
        }
        let delta = seq.ripple_trim_clip_all_tracks(sk_a, 1.9);
        assert!(
            (delta - 0.2).abs() < 1.0e-4,
            "timeline clamped delta={delta}"
        );
        let late = find_clip(&seq, tr_late);
        assert!((late.start_s - 1.7).abs() < 1.0e-4);
        assert!((late.end_s() - 8.0).abs() < 1.0e-4);
        assert!((find_clip(&seq, sk_b).start_s - 1.4).abs() < 1.0e-4);

        // Shrink pulls followers left but stops at zero.
        let (mut seq, sk_a, sk_b, _, tr_late, cam_mid) = make(8.0);
        let delta = seq.ripple_trim_clip_all_tracks(sk_a, 0.8);
        assert!((delta + 0.4).abs() < 1.0e-4, "shrink delta={delta}");
        assert!((find_clip(&seq, sk_b).start_s - 0.8).abs() < 1.0e-4);
        assert!((find_clip(&seq, tr_late).start_s - 1.1).abs() < 1.0e-4);
        assert!((find_clip(&seq, cam_mid).start_s - 0.8).abs() < 1.0e-4);
        let floor = seq.ripple_trim_clip_all_tracks(sk_a, -5.0);
        assert!((floor + 0.6).abs() < 1.0e-4, "min duration delta={floor}");
        assert!((find_clip(&seq, sk_a).duration_s - 0.2).abs() < 1.0e-4);

        // Ripple delete A: later same-track B and clips starting after A's end
        // collapse left by A's duration; earlier clips are untouched.
        let (mut seq, sk_a, sk_b, tr_early, tr_late, cam_mid) = make(8.0);
        seq.select_clip(Some(sk_a));
        assert!(seq.ripple_delete_clip(sk_a));
        assert_eq!(seq.selected_clip, None);
        assert_eq!(seq.tracks[0].clips.len(), 1);
        let b = find_clip(&seq, sk_b);
        assert!((b.start_s - 0.0).abs() < 1.0e-4, "B start={}", b.start_s);
        let late = find_clip(&seq, tr_late);
        assert!(
            (late.start_s - 0.3).abs() < 1.0e-4,
            "late start={}",
            late.start_s
        );
        let cam = find_clip(&seq, cam_mid);
        assert!(
            (cam.start_s - 0.0).abs() < 1.0e-4,
            "cam start={}",
            cam.start_s
        );
        assert!((find_clip(&seq, tr_early).start_s).abs() < 1.0e-4);
        assert!(AnimationSequence::from_json(&seq.to_json().unwrap()).is_ok());
        assert!(!seq.ripple_delete_clip(sk_a), "already deleted");

        // Slide requires abutting neighbours and clamps to them.
        let (mut slide, _sk_a, _, _, _, _) = make(8.0);
        // sk_a is first on its track; create an abutting chain on a fresh
        // transform track.
        let tr_track = slide.alloc_id();
        let p = slide.alloc_id();
        let q = slide.alloc_id();
        let r = slide.alloc_id();
        let key = |time_s: f32, x: f32| TransformKey {
            time_s,
            position_mm: [x, 1600.0, -6800.0],
            yaw_deg: 0.0,
            scale: 1.0,
            ..Default::default()
        };
        slide.tracks.push(SequenceTrack {
            id: tr_track,
            name: "slide".to_owned(),
            kind: TrackKind::Transform,
            actor_id: Some(5),
            clips: vec![
                SequenceClip {
                    id: p,
                    name: "P".to_owned(),
                    start_s: 0.0,
                    duration_s: 2.0,
                    fade_curve: FadeCurve::Linear,
                    kind: ClipKind::Transform {
                        actor_id: 5,
                        keys: vec![key(0.0, 0.0), key(2.0, 200.0)],
                    },
                },
                SequenceClip {
                    id: q,
                    name: "Q".to_owned(),
                    start_s: 2.0,
                    duration_s: 2.0,
                    fade_curve: FadeCurve::Linear,
                    kind: ClipKind::Transform {
                        actor_id: 5,
                        keys: vec![key(0.0, 0.0), key(2.0, 100.0)],
                    },
                },
                SequenceClip {
                    id: r,
                    name: "R".to_owned(),
                    start_s: 4.0,
                    duration_s: 2.0,
                    fade_curve: FadeCurve::Linear,
                    kind: ClipKind::Transform {
                        actor_id: 5,
                        keys: vec![key(0.0, 300.0), key(2.0, 500.0)],
                    },
                },
            ],
        });
        let r_x = |slide: &mut AnimationSequence, t: f32| -> f32 {
            slide.seek(t);
            slide
                .sample()
                .transforms
                .iter()
                .find(|entry| entry.actor_id == 5)
                .unwrap()
                .position_mm[0]
        };
        let r_before = r_x(&mut slide, 4.75);
        assert!((r_before - 375.0).abs() < 0.05);
        let q_x = |slide: &mut AnimationSequence, t: f32| -> f32 {
            slide.seek(t);
            slide
                .sample()
                .transforms
                .iter()
                .find(|entry| entry.actor_id == 5)
                .unwrap()
                .position_mm[0]
        };
        assert!((q_x(&mut slide, 3.0) - 50.0).abs() < 0.05);
        let applied = slide.slide_clip(q, 0.5);
        assert!((applied - 0.5).abs() < 1.0e-4, "applied={applied}");
        assert!((find_clip(&slide, p).duration_s - 2.5).abs() < 1.0e-4);
        assert!((find_clip(&slide, q).start_s - 2.5).abs() < 1.0e-4);
        let r_after = find_clip(&slide, r);
        assert!((r_after.start_s - 4.5).abs() < 1.0e-4);
        assert!((r_after.duration_s - 1.5).abs() < 1.0e-4);
        assert!(
            (q_x(&mut slide, 3.5) - 50.0).abs() < 0.05,
            "Q content rides with Q"
        );
        let r_kept = r_x(&mut slide, 4.75);
        assert!(
            (r_kept - r_before).abs() < 0.1,
            "R timeline content anchored: before={r_before} after={r_kept}"
        );
        assert!(AnimationSequence::from_json(&slide.to_json().unwrap()).is_ok());
        // Clamp overshoot by the right neighbour's minimum 0.2 s.
        let (mut slide2, _, _, _, _, _) = make(8.0);
        let s2_track_id = slide2.alloc_id();
        let p2 = slide2.alloc_id();
        let q2 = slide2.alloc_id();
        let r2 = slide2.alloc_id();
        slide2.tracks.push(SequenceTrack {
            id: s2_track_id,
            name: "s2".to_owned(),
            kind: TrackKind::Skeleton,
            actor_id: Some(3),
            clips: vec![
                SequenceClip {
                    id: p2,
                    name: "P".to_owned(),
                    start_s: 0.0,
                    duration_s: 1.0,
                    fade_curve: FadeCurve::Linear,
                    kind: ClipKind::Skeleton {
                        actor_id: 3,
                        clip_name: "Walk".to_owned(),
                        source_duration_s: 2.0,
                        source_in_s: 0.0,
                    },
                },
                SequenceClip {
                    id: q2,
                    name: "Q".to_owned(),
                    start_s: 1.0,
                    duration_s: 1.0,
                    fade_curve: FadeCurve::Linear,
                    kind: ClipKind::Skeleton {
                        actor_id: 3,
                        clip_name: "Walk".to_owned(),
                        source_duration_s: 2.0,
                        source_in_s: 0.0,
                    },
                },
                SequenceClip {
                    id: r2,
                    name: "R".to_owned(),
                    start_s: 2.0,
                    duration_s: 1.0,
                    fade_curve: FadeCurve::Linear,
                    kind: ClipKind::Skeleton {
                        actor_id: 3,
                        clip_name: "Walk".to_owned(),
                        source_duration_s: 2.0,
                        source_in_s: 0.0,
                    },
                },
            ],
        });
        let track = slide2.tracks.len() - 1;
        let q_id = slide2.tracks[track].clips[1].id;
        let r_id = slide2.tracks[track].clips[2].id;
        let applied = slide2.slide_clip(q_id, 5.0);
        assert!(
            (applied - 0.8).abs() < 1.0e-4,
            "clamped to R min: {applied}"
        );
        assert!((slide2.tracks[track].clips[2].duration_s - 0.2).abs() < 1.0e-4);
        assert!((slide2.clip_source_in(r_id).unwrap() - 0.8).abs() < 1.0e-4);
        // First/last clips and gapped chains refuse to slide.
        let p_id = slide2.tracks[track].clips[0].id;
        assert_eq!(slide2.slide_clip(p_id, 0.1), 0.0);
        assert_eq!(slide2.slide_clip(r_id, 0.1), 0.0);
        slide2.move_clip(r_id, 2.5);
        assert_eq!(slide2.slide_clip(q_id, 0.1), 0.0);
    }
}
