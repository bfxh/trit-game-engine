//! Editor host UI (runs in the `trit-studio` process, outside the 3D viewport
//! process): desktop-style Liquid Glass shell with a menu/top bar, asset
//! sidebar, embedded viewport frame, inspector card and a non-linear
//! animation sequencer (tracks, clips, keyframes, playhead, transport).

use std::path::{Path, PathBuf};

use lssmj_scene_wgpu::UiImage;

use crate::animation_sequence::{
    AnimationSequence, ClipKind, CurveTemplate, KeyInterp, SequenceClip, TrackKind, TransformKey,
};
use crate::editor_protocol::ViewportEvent;
use crate::studio::{StageLayout, StudioInput, StudioState};
use crate::studio_ui::{ACCENT, EDITOR_ACCENT, EDITOR_DIM, EDITOR_TEXT, PaintCtx, rect_contains};
use crate::video_lib::VideoSummary;

/// Desktop editor host layout (physical pixels, top-left origin).
#[derive(Clone, Copy, Debug)]
pub struct HostLayout {
    pub width: f32,
    pub height: f32,
    pub scale: f32,
    /// Full-width glass top bar (brand, search, mode, low motion).
    pub top_bar: [f32; 4],
    /// Left asset sidebar.
    pub assets: [f32; 4],
    /// Right inspector card.
    pub inspector: [f32; 4],
    /// Center viewport frame (glass header + border).
    pub viewport_frame: [f32; 4],
    /// Embedded child window rectangle (host client pixels).
    pub viewport_content: [f32; 4],
    /// Bottom animation sequencer panel.
    pub timeline: [f32; 4],
}

pub fn host_layout(width: f32, height: f32) -> HostLayout {
    // Fit both axes: tall narrow windows scale down instead of overflowing the
    // side panels; 1280x800 keeps the reference scale (1.333).
    let s = (height / 600.0).min(width / 960.0).clamp(0.72, 2.0);
    let gap = 8.0 * s;
    // Compact windows keep the chrome rows at a readable minimum height
    // instead of scaling controls below their glyph size.
    let top_h = 40.0 * s.max(0.92);
    let timeline_h = (206.0 * s.max(0.94)).min(height * 0.42);
    let top_bar = [gap, gap, (width - 2.0 * gap).max(1.0), top_h];
    let timeline = [
        gap,
        height - gap - timeline_h,
        (width - 2.0 * gap).max(1.0),
        timeline_h,
    ];
    let mid_y = gap + top_h + gap;
    let mid_h = (timeline[1] - gap - mid_y).max(120.0);
    let left_w = (218.0 * s).min((width * 0.26).max(168.0 * s));
    let right_w = (254.0 * s).min((width * 0.31).max(190.0 * s));
    let assets = [gap, mid_y, left_w, mid_h];
    let inspector = [width - gap - right_w, mid_y, right_w, mid_h];
    let center_x = assets[0] + assets[2] + gap;
    let center_w = (inspector[0] - gap - center_x).max(180.0);
    let viewport_frame = [center_x, mid_y, center_w, mid_h];
    let header_h = 24.0 * s;
    let inset = 3.0 * s;
    let viewport_content = [
        center_x + inset,
        mid_y + header_h + inset,
        (center_w - 2.0 * inset).max(120.0),
        (mid_h - header_h - 2.0 * inset).max(80.0),
    ];
    HostLayout {
        width,
        height,
        scale: s,
        top_bar,
        assets,
        inspector,
        viewport_frame,
        viewport_content,
        timeline,
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct TimelineGeometry {
    pub header: [f32; 4],
    pub ruler: [f32; 4],
    pub track_headers: [f32; 4],
    pub lanes: [f32; 4],
    pub lane_x: f32,
    pub lane_w: f32,
    pub tracks_y: f32,
    pub track_h: f32,
    pub visible_tracks: usize,
    pub scale: f32,
    pub view_start_s: f32,
    pub view_span_s: f32,
}

pub(crate) fn timeline_geometry(
    layout: &HostLayout,
    track_count: usize,
    view_start_s: f32,
    view_span_s: f32,
    duration_s: f32,
) -> TimelineGeometry {
    let s = layout.scale;
    let [x, y, w, h] = layout.timeline;
    let pad = 10.0 * s;
    let header_h = 68.0 * s.max(0.88);
    let header = [x + pad, y + 4.0 * s, (w - 2.0 * pad).max(40.0), header_h];
    let content_top = y + 4.0 * s + header_h + 4.0 * s;
    let ruler_h = 17.0 * s.max(0.86);
    let headers_w = (150.0 * s).min((w * 0.34).max(96.0));
    let lane_x = x + pad + headers_w;
    let lane_w = (x + w - pad - lane_x).max(40.0);
    let ruler = [lane_x, content_top, lane_w, ruler_h];
    let tracks_y = content_top + ruler_h + 1.0;
    let lanes_h = (y + h - pad - tracks_y).max(20.0);
    let min_row = (22.0 * s).max(20.0);
    let max_tracks = ((lanes_h / min_row).floor() as usize).max(1);
    let visible_tracks = track_count.min(max_tracks);
    let track_h = if visible_tracks == 0 {
        36.0 * s
    } else {
        // Never clamp above the available lane height: doing so pushed the
        // last visible track past the glass panel's rounded bottom edge.
        (lanes_h / visible_tracks as f32).min(40.0 * s).max(min_row)
    };
    let duration_s = duration_s.max(1.0e-3);
    let view_span_s = view_span_s.clamp(0.25, duration_s);
    let view_start_s = view_start_s.clamp(0.0, (duration_s - view_span_s).max(0.0));
    TimelineGeometry {
        header,
        ruler,
        track_headers: [x + pad, tracks_y, headers_w, lanes_h],
        lanes: [lane_x, tracks_y, lane_w, lanes_h],
        lane_x,
        lane_w,
        tracks_y,
        track_h,
        visible_tracks,
        scale: s,
        view_start_s,
        view_span_s,
    }
}

fn clip_rect(
    geom: &TimelineGeometry,
    track_index: usize,
    clip: &SequenceClip,
    _duration: f32,
) -> [f32; 4] {
    let span = geom.view_span_s.max(1.0e-3);
    let x = geom.lane_x + ((clip.start_s - geom.view_start_s) / span) * geom.lane_w;
    let w = ((clip.duration_s / span) * geom.lane_w).max(3.0 * geom.scale);
    let y = geom.tracks_y + track_index as f32 * geom.track_h;
    [x, y + 2.0 * geom.scale, w, geom.track_h - 4.0 * geom.scale]
}

fn time_at_x(geom: &TimelineGeometry, x: f32, _duration: f32) -> f32 {
    geom.view_start_s
        + (((x - geom.lane_x) / geom.lane_w.max(1.0)).clamp(0.0, 1.0)) * geom.view_span_s
}

fn time_to_x(geom: &TimelineGeometry, time_s: f32) -> f32 {
    geom.lane_x + ((time_s - geom.view_start_s) / geom.view_span_s.max(1.0e-3)) * geom.lane_w
}

fn timeline_grid_step(view_span_s: f32) -> f32 {
    ruler_tick_step(view_span_s.max(1.0e-3)) * 0.5
}

fn snap_threshold_s(geom: &TimelineGeometry) -> f32 {
    let px = 8.0 * geom.scale;
    (px / geom.lane_w.max(1.0)) * geom.view_span_s.max(1.0e-3)
}

fn key_screen_pos(
    geom: &TimelineGeometry,
    track_index: usize,
    clip: &SequenceClip,
    key_time: f32,
) -> [f32; 2] {
    let rect = clip_rect(geom, track_index, clip, 0.0);
    [
        rect[0] + (key_time / clip.duration_s.max(0.01)).clamp(0.0, 1.0) * rect[2],
        rect[1] + rect[3] * 0.62,
    ]
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SnapKind {
    Grid,
    Keyframe,
    Playhead,
    Marker,
}

impl SnapKind {
    fn label(self) -> &'static str {
        match self {
            Self::Grid => "网格",
            Self::Keyframe => "关键帧",
            Self::Playhead => "播放头",
            Self::Marker => "游标",
        }
    }

    fn priority(self) -> u8 {
        match self {
            Self::Playhead => 0,
            Self::Marker => 1,
            Self::Keyframe => 2,
            Self::Grid => 3,
        }
    }
}

#[derive(Clone, Debug)]
struct SnapHint {
    time_s: f32,
    label: String,
    ttl_s: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
enum EditTool {
    #[default]
    Normal,
    /// Dragging a clip's right edge shifts following clips on the track.
    Ripple,
    /// Dragging the cut between two abutting clips moves both edges.
    Roll,
    /// Dragging a clip's body shifts its source content in place.
    Slip,
    /// Dragging a clip's body moves it while abutting neighbours absorb the move.
    Slide,
}

#[derive(Clone, Debug)]
enum TimelineDrag {
    Playhead,
    BoxSelect {
        anchor_pointer: [f32; 2],
        additive: bool,
        base_selection: Vec<(u64, usize)>,
    },
    ClipMove {
        clip_id: u64,
        grab_offset_s: f32,
    },
    ClipTrim {
        clip_id: u64,
    },
    ClipRipple {
        clip_id: u64,
        base_end_s: f32,
        all_tracks: bool,
    },
    ClipSlide {
        clip_id: u64,
        base: Box<AnimationSequence>,
        press_time_s: f32,
    },
    RollTrim {
        left_id: u64,
        right_id: u64,
        base: Box<AnimationSequence>,
        press_time_s: f32,
    },
    ClipSlip {
        clip_id: u64,
        base: Box<AnimationSequence>,
        press_time_s: f32,
    },
    Keyframes {
        anchor_original_timeline_s: f32,
        press_time_s: f32,
        originals: Vec<(u64, usize, f32)>,
    },
    CurvePoint {
        clip_id: u64,
        key_index: usize,
        channel: usize,
        clip_start_s: f32,
        press_time_s: f32,
        press_value: f32,
        orig_local_s: f32,
        orig_value: f32,
    },
    CurveHandle {
        clip_id: u64,
        key_index: usize,
        channel: usize,
        is_out: bool,
        clip_start_s: f32,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TimelineMenuAction {
    DeleteKeys,
    SelectAllKeys,
    ClearKeySelection,
    SplitClip,
    AddKeyframe,
    DuplicateClip,
    DeleteClip,
    RippleDeleteClip,
    SetPlayheadHere,
    SetCursorMarker,
    ClearCursorMarker,
}

#[derive(Clone, Debug)]
struct TimelineMenuEntry {
    action: Option<TimelineMenuAction>,
    label: String,
    enabled: bool,
}

#[derive(Clone, Debug)]
struct TimelineMenuTarget {
    anchor: [f32; 2],
    time_s: f32,
}

fn curve_editor_layout(geom: &TimelineGeometry, layout: &HostLayout) -> ([f32; 4], [f32; 4]) {
    let s = layout.scale;
    let [lx, ly, lw, lh] = geom.lanes;
    let top_h = (24.0 * s).min(lh * 0.32).max(16.0 * s);
    let top_bar = [lx, ly, lw, top_h];
    let graph_h = (lh - top_h - 2.0 * s).max(18.0 * s);
    let graph = [lx, ly + top_h + 2.0 * s, lw, graph_h];
    (top_bar, graph)
}

fn curve_value_range(clip: &SequenceClip, channel: usize) -> (f32, f32) {
    let mut min = f32::INFINITY;
    let mut max = f32::NEG_INFINITY;
    for index in 0..clip.kind.key_count() {
        if let Some(value) = clip.kind.key_channel_value(index, channel) {
            min = min.min(value);
            max = max.max(value);
        }
    }
    if !min.is_finite() || !max.is_finite() {
        return (0.0, 1.0);
    }
    if (max - min).abs() < 1.0e-3 {
        let pad = (max.abs() * 0.1).max(1.0);
        return (min - pad, max + pad);
    }
    let pad = (max - min) * 0.14;
    (min - pad, max + pad)
}

fn curve_value_to_y(graph: [f32; 4], range: (f32, f32), value: f32) -> f32 {
    let (lo, hi) = range;
    let t = ((value - lo) / (hi - lo).max(1.0e-6)).clamp(0.0, 1.0);
    graph[1] + graph[3] * (1.0 - t)
}

fn curve_y_to_value(graph: [f32; 4], range: (f32, f32), y: f32) -> f32 {
    let (lo, hi) = range;
    let t = (1.0 - (y - graph[1]) / graph[3].max(1.0)).clamp(0.0, 1.0);
    lo + (hi - lo) * t
}

fn format_curve_value(value: f32) -> String {
    if value.abs() >= 1000.0 {
        format!("{value:.0}")
    } else if value.abs() >= 10.0 {
        format!("{value:.1}")
    } else {
        format!("{value:.2}")
    }
}

fn curve_handle_points(
    sequence: &AnimationSequence,
    clip_id: u64,
    key_index: usize,
    channel: usize,
    key_t: f32,
    key_v: f32,
    times: &[f32],
) -> (Option<[f32; 2]>, Option<[f32; 2]>) {
    let stored = sequence
        .key_handle(clip_id, key_index, channel)
        .unwrap_or([0.0; 4]);
    let mut out = None;
    let mut inn = None;
    if key_index + 1 < times.len() {
        let dt = if stored[2] > 1.0e-5 {
            stored[2]
        } else {
            (times[key_index + 1] - key_t) / 3.0
        };
        let dv = if stored[2] > 1.0e-5 { stored[3] } else { 0.0 };
        out = Some([key_t + dt, key_v + dv]);
    }
    if key_index > 0 {
        let dt = if stored[0] > 1.0e-5 {
            stored[0]
        } else {
            (key_t - times[key_index - 1]) / 3.0
        };
        let dv = if stored[0] > 1.0e-5 { stored[1] } else { 0.0 };
        inn = Some([key_t - dt, key_v + dv]);
    }
    (out, inn)
}

fn draw_line_segment(
    ctx: &mut PaintCtx<'_>,
    a: [f32; 2],
    b: [f32; 2],
    thickness: f32,
    color: [f32; 4],
) {
    let dx = b[0] - a[0];
    let dy = b[1] - a[1];
    let length = (dx * dx + dy * dy).sqrt();
    if length < 0.5 {
        return;
    }
    let steps = ((length / 4.0).ceil() as usize).clamp(1, 96);
    for step in 0..steps {
        let u0 = step as f32 / steps as f32;
        let u1 = (step + 1) as f32 / steps as f32;
        let x0 = a[0] + dx * u0;
        let y0 = a[1] + dy * u0;
        let x1 = a[0] + dx * u1;
        let y1 = a[1] + dy * u1;
        ctx.ui.rect(
            [
                x0.min(x1) - thickness * 0.5,
                y0.min(y1) - thickness * 0.5,
                (x1 - x0).abs() + thickness,
                (y1 - y0).abs() + thickness,
            ],
            color,
        );
    }
}

fn timeline_menu_layout(
    layout: &HostLayout,
    anchor: [f32; 2],
    entries: &[TimelineMenuEntry],
) -> ([f32; 4], Vec<[f32; 4]>) {
    let s = layout.scale;
    let item_h = 16.0 * s;
    let sep_h = 4.0 * s;
    let pad = 4.0 * s;
    let width = 178.0 * s;
    let mut height = pad * 2.0;
    for entry in entries {
        height += if entry.action.is_some() {
            item_h
        } else {
            sep_h
        };
    }
    let area = layout.timeline;
    let min_x = area[0] + 4.0 * s;
    let max_x = (area[0] + area[2] - width - 4.0 * s).max(min_x);
    let x = (anchor[0] + 6.0 * s).clamp(min_x, max_x);
    let min_y = area[1] + 4.0 * s;
    let bottom = area[1] + area[3] - 4.0 * s;
    let mut y = anchor[1] + 6.0 * s;
    if y + height > bottom {
        y = anchor[1] - 6.0 * s - height;
    }
    let y = y.clamp(min_y, (bottom - height).max(min_y));
    let rect = [x, y, width, height];
    let mut rects = Vec::with_capacity(entries.len());
    let mut cy = y + pad;
    for entry in entries {
        if entry.action.is_some() {
            rects.push([x + pad * 0.5, cy, width - pad, item_h]);
            cy += item_h;
        } else {
            rects.push([x + pad, cy, width - pad * 2.0, sep_h]);
            cy += sep_h;
        }
    }
    (rect, rects)
}

/// Host process state: editor state (shared catalog/actors/camera/animation
/// data), animation sequence, timeline interaction and viewport process link.
pub struct EditorHostState {
    /// Scene/asset/animation state synced with the viewport process.
    pub studio: StudioState,
    /// Non-linear animation sequence shown in the bottom panel.
    pub sequence: AnimationSequence,
    timeline_drag: Option<TimelineDrag>,
    timeline_drag_recorded: bool,
    timeline_press_pointer: [f32; 2],
    active: Option<u32>,
    viewport_hwnd: Option<i64>,
    viewport_pid: Option<u32>,
    viewport_embedded: bool,
    animation_path: Option<PathBuf>,
    undo_stack: Vec<AnimationSequence>,
    redo_stack: Vec<AnimationSequence>,
    timeline_view_start_s: f32,
    timeline_view_span_s: f32,
    selected_keys: Vec<(u64, usize)>,
    snap_enabled: bool,
    snap_grid: bool,
    snap_keyframes: bool,
    snap_playhead: bool,
    snap_cursor: bool,
    cursor_marker_s: Option<f32>,
    timeline_snap_hint: Option<SnapHint>,
    timeline_menu: Option<TimelineMenuTarget>,
    curve_mode: bool,
    curve_channel: usize,
    curve_template: CurveTemplate,
    edit_tool: EditTool,
    pub status_extra: String,
}

impl EditorHostState {
    /// Creates the host editor bound to the asset root (or empty in tests).
    pub fn new(root: Option<PathBuf>) -> Self {
        let animation_path = root
            .as_ref()
            .map(|root| root.join("animations/studio_sequence.motion.json"));
        let mut studio = match root {
            Some(root) => StudioState::with_asset_root(root).unwrap_or_else(|_| StudioState::new()),
            None => StudioState::new(),
        };
        studio.inline_animation_controls = false;
        let hero = studio.selected_actor_id().unwrap_or(1);
        let (position, yaw, scale) =
            studio
                .actor_transform(hero)
                .unwrap_or(([0.0, 1600.0, -6800.0], -18.0, 1.5));
        let skeleton = studio.actor_model(hero).and_then(|stats| {
            if stats.skinned && stats.duration_s > 0.0 {
                let name = stats
                    .clips
                    .first()
                    .map(|(name, _)| name.clone())
                    .unwrap_or_else(|| "clip0".to_owned());
                Some((name, stats.duration_s))
            } else {
                None
            }
        });
        let mut sequence = AnimationSequence::new_default(
            hero,
            position,
            yaw,
            scale,
            skeleton
                .as_ref()
                .map(|(name, duration)| (name.as_str(), *duration)),
        );
        let mut status_extra = String::new();
        if let Some(path) = animation_path.as_ref()
            && path.is_file()
        {
            match std::fs::read_to_string(path)
                .map_err(|error| error.to_string())
                .and_then(|text| AnimationSequence::from_json(&text))
            {
                Ok(mut loaded) => {
                    loaded.mark_dirty();
                    sequence = loaded;
                }
                Err(error) => status_extra = format!("动画时间线读取失败: {error}"),
            }
        }
        let sequence_duration = sequence.duration_s.max(1.0);
        Self {
            studio,
            sequence,
            timeline_drag: None,
            timeline_drag_recorded: false,
            timeline_press_pointer: [0.0; 2],
            active: None,
            viewport_hwnd: None,
            viewport_pid: None,
            viewport_embedded: false,
            animation_path,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            timeline_view_start_s: 0.0,
            timeline_view_span_s: sequence_duration,
            selected_keys: Vec::new(),
            snap_enabled: true,
            snap_grid: true,
            snap_keyframes: true,
            snap_playhead: true,
            snap_cursor: true,
            cursor_marker_s: None,
            timeline_snap_hint: None,
            timeline_menu: None,
            curve_mode: false,
            curve_channel: 0,
            curve_template: CurveTemplate::Linear,
            edit_tool: EditTool::Normal,
            status_extra,
        }
    }

    /// Path of the persisted timeline (`assets/animations/studio_sequence.motion.json`).
    pub fn animation_path(&self) -> Option<&Path> {
        self.animation_path.as_deref()
    }

    fn push_sequence_snapshot(&mut self) {
        const UNDO_LIMIT: usize = 64;
        if self.undo_stack.len() >= UNDO_LIMIT {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(self.sequence.clone());
        self.redo_stack.clear();
    }

    /// Whether the timeline has an undo snapshot.
    pub fn can_undo_sequence(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    /// Whether the timeline has a redo snapshot.
    pub fn can_redo_sequence(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    /// Undoes the last timeline edit (clip/keyframe/track operations).
    pub fn undo_sequence(&mut self) -> bool {
        let Some(previous) = self.undo_stack.pop() else {
            return false;
        };
        let current = std::mem::replace(&mut self.sequence, previous);
        self.redo_stack.push(current);
        self.selected_keys.clear();
        self.timeline_menu = None;
        self.timeline_snap_hint = None;
        self.timeline_drag = None;
        self.sequence.mark_dirty();
        self.apply_sequence();
        self.status_extra = "时间线: 已撤销".to_owned();
        true
    }

    /// Redoes the last undone timeline edit.
    pub fn redo_sequence(&mut self) -> bool {
        let Some(next) = self.redo_stack.pop() else {
            return false;
        };
        let current = std::mem::replace(&mut self.sequence, next);
        self.undo_stack.push(current);
        self.selected_keys.clear();
        self.timeline_menu = None;
        self.timeline_snap_hint = None;
        self.timeline_drag = None;
        self.sequence.mark_dirty();
        self.apply_sequence();
        self.status_extra = "时间线: 已重做".to_owned();
        true
    }

    /// Saves the timeline as `trit-animation 1` JSON to the animation path.
    pub fn save_sequence(&mut self) -> Result<PathBuf, String> {
        let path = self
            .animation_path
            .clone()
            .ok_or_else(|| "未绑定素材目录，无法保存动画时间线".to_owned())?;
        let json = self.sequence.to_json()?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        std::fs::write(&path, json).map_err(|error| error.to_string())?;
        self.studio
            .set_status(format!("动画时间线已保存: {}", path.display()));
        self.status_extra = "时间线已保存".to_owned();
        Ok(path)
    }

    /// Loads and validates the timeline JSON; on failure the current timeline
    /// is kept unchanged.
    pub fn load_sequence(&mut self) -> Result<(), String> {
        let path = self
            .animation_path
            .clone()
            .ok_or_else(|| "未绑定素材目录，无法读取动画时间线".to_owned())?;
        let text = std::fs::read_to_string(&path).map_err(|error| error.to_string())?;
        let mut loaded = AnimationSequence::from_json(&text)?;
        loaded.mark_dirty();
        self.sequence = loaded;
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.timeline_drag = None;
        self.selected_keys.clear();
        self.timeline_menu = None;
        self.timeline_snap_hint = None;
        self.cursor_marker_s = None;
        self.fit_timeline();
        self.apply_sequence();
        self.studio
            .set_status(format!("动画时间线已读取: {}", path.display()));
        self.status_extra = "时间线已读取".to_owned();
        Ok(())
    }

    fn clamp_timeline_view(&mut self) {
        let total = self.sequence.duration_s.max(0.25);
        self.timeline_view_span_s = self.timeline_view_span_s.clamp(0.25, total);
        let max_start = (total - self.timeline_view_span_s).max(0.0);
        self.timeline_view_start_s = self.timeline_view_start_s.clamp(0.0, max_start);
    }

    /// Zoom the timeline view by `factor` (<1 zooms in) anchored at `anchor_s`.
    pub fn zoom_timeline(&mut self, factor: f32, anchor_s: f32) {
        if !factor.is_finite() || factor <= 0.0 {
            return;
        }
        let total = self.sequence.duration_s.max(0.25);
        let old_span = self.timeline_view_span_s.max(0.01);
        let min_span = (total / 64.0).max(0.5).min(total);
        let new_span = (old_span * factor).clamp(min_span, total);
        let frac = ((anchor_s - self.timeline_view_start_s) / old_span).clamp(0.0, 1.0);
        self.timeline_view_span_s = new_span;
        self.timeline_view_start_s = anchor_s - frac * new_span;
        self.clamp_timeline_view();
    }

    /// Pans the timeline view horizontally by `delta_s` seconds.
    pub fn pan_timeline(&mut self, delta_s: f32) {
        if delta_s.is_finite() {
            self.timeline_view_start_s += delta_s;
            self.clamp_timeline_view();
        }
    }

    /// Fits the whole timeline into the lane area.
    pub fn fit_timeline(&mut self) {
        self.timeline_view_start_s = 0.0;
        self.timeline_view_span_s = self.sequence.duration_s.max(0.25);
    }

    fn announce_timeline_view(&mut self) {
        self.status_extra = format!(
            "时间线视图 {:.2}s – {:.2}s（跨度 {:.2}s）",
            self.timeline_view_start_s,
            self.timeline_view_start_s + self.timeline_view_span_s,
            self.timeline_view_span_s
        );
    }

    /// Adds a decoded video asset from the studio library to the timeline's
    /// video track at the playhead, with an undo snapshot.
    pub fn add_video_summary_to_timeline(&mut self, summary: &VideoSummary) -> Option<u64> {
        let playhead = self.sequence.playhead_s;
        let before = self.sequence.clone();
        let Some(clip_id) = self
            .sequence
            .add_video_clip(&summary.id, summary.duration_s, playhead)
        else {
            self.status_extra = "无法添加视频剪辑（轨道数已达上限 8）".to_owned();
            return None;
        };
        self.push_sequence_before(before);
        self.selected_keys.clear();
        self.timeline_snap_hint = None;
        let start = self
            .sequence
            .find_clip(clip_id)
            .and_then(|(track, index)| self.sequence.tracks[track].clips.get(index))
            .map(|clip| clip.start_s)
            .unwrap_or(playhead);
        self.status_extra = format!("已添加视频剪辑 {} @ {:.2}s", summary.name, start);
        Some(clip_id)
    }

    /// Adds a library video by id to the timeline (returns `None` when the
    /// library has no such asset).
    pub fn add_video_asset_to_timeline(&mut self, asset_id: &str) -> Option<u64> {
        let summary = self
            .studio
            .video_library()
            .find(asset_id)
            .map(|asset| asset.summary());
        match summary {
            Some(summary) => self.add_video_summary_to_timeline(&summary),
            None => {
                self.status_extra = format!("视频素材不存在: {asset_id}");
                None
            }
        }
    }

    /// Imports (decodes) a video file and appends it to the timeline video
    /// track; used by drag-and-drop and tests.
    pub fn import_video_file(&mut self, path: &Path) -> Result<String, String> {
        let summary = self.studio.import_video_path(path)?;
        let clip = self.add_video_summary_to_timeline(&summary);
        if clip.is_some() {
            Ok(format!(
                "已导入视频 {} · {}×{} · {} 帧 · {:.2}s · 已加入视频轨",
                summary.name,
                summary.width,
                summary.height,
                summary.frame_count,
                summary.duration_s
            ))
        } else {
            Err(format!(
                "已导入视频 {}，但未能添加到时间线（{}）",
                summary.name, self.status_extra
            ))
        }
    }

    /// Records a transform/camera keyframe at the playhead using the current
    /// studio actor transform / camera (pause + pose actor → record workflow).
    pub fn add_keyframe_at_playhead(&mut self) -> bool {
        let Some(clip) = self.sequence.selected_clip().cloned() else {
            self.status_extra = "先选中一个变换/镜头剪辑，再在播放头处打关键帧".to_owned();
            return false;
        };
        let playhead = self.sequence.playhead_s;
        if playhead < clip.start_s - 1.0e-4 || playhead > clip.end_s() + 1.0e-4 {
            self.status_extra = "播放头不在选中剪辑范围内".to_owned();
            return false;
        }
        let local = (playhead - clip.start_s).clamp(0.0, clip.duration_s);
        let before = self.sequence.clone();
        let added = match &clip.kind {
            ClipKind::Skeleton { .. } => {
                self.status_extra = "骨骼剪辑没有可编辑关键帧（在时间线拖动剪辑即可）".to_owned();
                false
            }
            ClipKind::Audio { .. } => {
                self.status_extra = "音频剪辑没有可编辑关键帧（使用滑移/滚动裁剪内容）".to_owned();
                false
            }
            ClipKind::Video { .. } => {
                self.status_extra = "视频剪辑没有可编辑关键帧（使用滑移/滚动裁剪内容）".to_owned();
                false
            }
            ClipKind::Transform { actor_id, .. } => {
                let Some((position_mm, yaw_deg, scale)) = self.studio.actor_transform(*actor_id)
                else {
                    self.status_extra = "选中的变换剪辑目标角色不存在".to_owned();
                    return false;
                };
                self.sequence.upsert_transform_key(
                    clip.id,
                    TransformKey {
                        time_s: local,
                        position_mm,
                        yaw_deg,
                        scale,
                        ..Default::default()
                    },
                )
            }
            ClipKind::Camera { .. } => {
                let camera = self.studio.camera_viewport();
                self.sequence.upsert_camera_key(
                    clip.id,
                    crate::animation_sequence::CameraKey {
                        time_s: local,
                        camera,
                        ..Default::default()
                    },
                )
            }
        };
        if added {
            self.push_sequence_before(before);
            self.sequence.select_clip(Some(clip.id));
            self.selected_keys.clear();
            let nearest = self.sequence.selected_clip().and_then(|selected| {
                selected
                    .kind
                    .key_times()
                    .iter()
                    .enumerate()
                    .min_by(|a, b| (a.1 - local).abs().total_cmp(&(b.1 - local).abs()))
                    .map(|(index, _)| index)
            });
            if let Some(index) = nearest {
                self.selected_keys.push((clip.id, index));
            }
            self.timeline_snap_hint = None;
            self.status_extra = format!("已在 {:.2}s 记录关键帧", playhead);
        }
        added
    }

    fn push_sequence_before(&mut self, before: AnimationSequence) {
        const UNDO_LIMIT: usize = 64;
        if self.undo_stack.len() >= UNDO_LIMIT {
            self.undo_stack.remove(0);
        }
        self.undo_stack.push(before);
        self.redo_stack.clear();
    }

    fn key_is_selected(&self, clip_id: u64, key_index: usize) -> bool {
        self.selected_keys
            .iter()
            .any(|&(cid, idx)| cid == clip_id && idx == key_index)
    }

    fn normalize_selected_keys(&mut self) {
        self.selected_keys.sort_unstable();
        self.selected_keys.dedup();
    }

    /// Number of keyframes currently selected in the timeline.
    pub fn selected_key_count(&self) -> usize {
        self.selected_keys.len()
    }

    fn total_key_count(&self) -> usize {
        self.sequence
            .tracks
            .iter()
            .flat_map(|track| track.clips.iter())
            .map(|clip| clip.kind.key_count())
            .sum()
    }

    /// Selects every editable keyframe on the timeline.
    pub fn select_all_keyframes(&mut self) -> usize {
        self.selected_keys.clear();
        for track in &self.sequence.tracks {
            for clip in &track.clips {
                for index in 0..clip.kind.key_count() {
                    self.selected_keys.push((clip.id, index));
                }
            }
        }
        self.normalize_selected_keys();
        let count = self.selected_keys.len();
        self.status_extra = if count == 0 {
            "时间线没有可编辑关键帧".to_owned()
        } else {
            format!("已全选 {count} 个关键帧")
        };
        count
    }

    /// Clears the keyframe selection, returning whether anything was selected.
    pub fn clear_key_selection(&mut self) -> bool {
        let had = !self.selected_keys.is_empty();
        self.selected_keys.clear();
        had
    }

    /// Deletes every selected keyframe (at least one key stays per clip).
    pub fn delete_selected_keyframes(&mut self) -> bool {
        if self.selected_keys.is_empty() {
            self.status_extra = "先在时间线点击或框选关键帧".to_owned();
            return false;
        }
        let wanted = self.selected_keys.len();
        let before = self.sequence.clone();
        let removed = self.sequence.delete_keyframes(&self.selected_keys);
        if removed > 0 {
            self.push_sequence_before(before);
            self.selected_keys.clear();
            self.timeline_snap_hint = None;
            self.status_extra = if removed < wanted {
                format!("已删除 {removed} 个关键帧（每片段至少保留 1 个）")
            } else {
                format!("已删除 {removed} 个关键帧")
            };
            true
        } else {
            self.status_extra = "关键帧无法删除（每个片段至少保留 1 个）".to_owned();
            false
        }
    }

    /// Duplicates the selected clip as one undoable edit.
    pub fn duplicate_selected_clip(&mut self) -> bool {
        self.push_sequence_snapshot();
        if self.sequence.duplicate_selected_clip() {
            true
        } else {
            let _ = self.undo_stack.pop();
            false
        }
    }

    /// Deletes the selected clip as one undoable edit.
    pub fn delete_selected_clip(&mut self) -> bool {
        self.push_sequence_snapshot();
        if self.sequence.delete_selected_clip() {
            self.selected_keys.clear();
            self.timeline_snap_hint = None;
            self.status_extra = "已删除剪辑".to_owned();
            true
        } else {
            let _ = self.undo_stack.pop();
            false
        }
    }

    /// Splits the selected clip at the playhead.
    pub fn split_clip_at_playhead(&mut self) -> bool {
        let before = self.sequence.clone();
        if self.sequence.split_selected_clip_at_playhead() {
            self.push_sequence_before(before);
            self.selected_keys.clear();
            self.timeline_snap_hint = None;
            self.status_extra = "已在播放头处分割剪辑".to_owned();
            true
        } else {
            self.status_extra = "播放头需位于选中剪辑内部（两侧至少 0.1s）".to_owned();
            false
        }
    }

    /// Closes the timeline context menu or clears a keyframe selection.
    pub fn dismiss_timeline_overlay(&mut self) -> bool {
        if self.timeline_menu.take().is_some() {
            return true;
        }
        if !self.selected_keys.is_empty() {
            self.selected_keys.clear();
            self.status_extra = "已清空关键帧选择".to_owned();
            return true;
        }
        false
    }

    /// Toggles the timeline between clip lanes and the curve editor.
    pub fn toggle_curve_mode(&mut self) {
        self.curve_mode = !self.curve_mode;
        self.timeline_drag = None;
        self.timeline_drag_recorded = false;
        self.timeline_menu = None;
        if self.curve_mode {
            let needs_select = self.sequence.selected_clip().is_none_or(|clip| {
                !matches!(
                    &clip.kind,
                    ClipKind::Transform { .. } | ClipKind::Camera { .. }
                )
            });
            if needs_select {
                let found = self
                    .sequence
                    .tracks
                    .iter()
                    .flat_map(|track| track.clips.iter())
                    .find(|clip| {
                        matches!(
                            &clip.kind,
                            ClipKind::Transform { .. } | ClipKind::Camera { .. }
                        )
                    })
                    .map(|clip| clip.id);
                if let Some(id) = found {
                    self.sequence.select_clip(Some(id));
                    self.selected_keys.clear();
                }
            }
            self.status_extra =
                "曲线编辑器 · 选频道与关键帧，切换 直线/阶梯/缓动/贝塞尔/钳制，套用曲线模板并拖手柄"
                    .to_owned();
        } else {
            self.status_extra = "已切回轨道剪辑视图".to_owned();
        }
    }

    fn slide_chain_ready(&self, clip_id: u64) -> bool {
        let Some((track_index, clip_index)) = self.sequence.find_clip(clip_id) else {
            return false;
        };
        let Some(track) = self.sequence.tracks.get(track_index) else {
            return false;
        };
        if clip_index == 0 || clip_index + 1 >= track.clips.len() {
            return false;
        }
        let prev = &track.clips[clip_index - 1];
        let current = &track.clips[clip_index];
        let next = &track.clips[clip_index + 1];
        (prev.end_s() - current.start_s).abs() <= 0.02
            && (next.start_s - current.end_s()).abs() <= 0.02
    }

    fn selected_curve_clip(&self) -> Option<SequenceClip> {
        let id = self.sequence.selected_clip?;
        self.clip_snapshot(id)
    }

    fn clip_snapshot(&self, clip_id: u64) -> Option<SequenceClip> {
        let (track_index, clip_index) = self.sequence.find_clip(clip_id)?;
        let clip = self
            .sequence
            .tracks
            .get(track_index)?
            .clips
            .get(clip_index)?;
        matches!(
            &clip.kind,
            ClipKind::Transform { .. } | ClipKind::Camera { .. }
        )
        .then(|| clip.clone())
    }

    fn apply_curve_interp(&mut self, clip_id: u64, interp: KeyInterp, selected: &[usize]) {
        if selected.is_empty() {
            self.status_extra = "先在曲线里点击选中关键帧（Shift 可多选）再设置插值".to_owned();
            return;
        }
        let before = self.sequence.clone();
        let mut changed = 0;
        for &index in selected {
            if self.sequence.set_key_interp(clip_id, index, interp) {
                changed += 1;
            }
        }
        if changed > 0 {
            self.push_sequence_before(before);
            self.timeline_snap_hint = None;
            self.status_extra = match interp {
                KeyInterp::Bezier => format!(
                    "已将 {changed} 个关键帧设为「{}」 · 拖动蓝色手柄调整切线",
                    interp.label(true)
                ),
                KeyInterp::AutoClamped => format!(
                    "已将 {changed} 个关键帧设为「{}」 · 切线自动放平，不过冲",
                    interp.label(true)
                ),
                _ => format!("已将 {changed} 个关键帧设为「{}」", interp.label(true)),
            };
        }
    }

    fn apply_curve_point_drag(
        &mut self,
        layout: &HostLayout,
        geom: &TimelineGeometry,
        pointer: [f32; 2],
        drag: &TimelineDrag,
    ) {
        let TimelineDrag::CurvePoint {
            clip_id,
            key_index,
            channel,
            clip_start_s,
            press_time_s,
            press_value,
            orig_local_s,
            orig_value,
        } = drag.clone()
        else {
            return;
        };
        let duration = self.sequence.duration_s;
        let time = time_at_x(geom, pointer[0], duration);
        let raw_global = clip_start_s + orig_local_s + (time - press_time_s);
        let threshold = snap_threshold_s(geom);
        let (snapped, snap_kind) =
            self.snap_time(raw_global, threshold, geom, &[(clip_id, key_index)]);
        self.sequence
            .move_keyframe(clip_id, key_index, snapped - clip_start_s);
        let actual_local = self
            .sequence
            .key_local_time(clip_id, key_index)
            .unwrap_or(orig_local_s);
        let actual_global = clip_start_s + actual_local;
        let (_, graph) = curve_editor_layout(geom, layout);
        if let Some(clip) = self.clip_snapshot(clip_id) {
            let range = curve_value_range(&clip, channel);
            let pointer_value = curve_y_to_value(graph, range, pointer[1]);
            let new_value = orig_value + (pointer_value - press_value);
            self.sequence
                .set_key_channel_value(clip_id, key_index, channel, new_value);
        }
        let actual_value = self
            .sequence
            .key_channel_value(clip_id, key_index, channel)
            .unwrap_or(orig_value);
        let label = self
            .clip_snapshot(clip_id)
            .and_then(|clip| clip.kind.channel_labels().get(channel).copied())
            .unwrap_or("值");
        if let Some(kind) = snap_kind
            && (actual_global - snapped).abs() <= 1.0e-3
        {
            let snap_label = format!("吸附 · {} {:.2}s", kind.label(), snapped);
            self.timeline_snap_hint = Some(SnapHint {
                time_s: snapped,
                label: snap_label,
                ttl_s: 999.0,
            });
            self.status_extra = format!(
                "曲线 · {label}={}  t={:.2}s · 吸附 {}",
                format_curve_value(actual_value),
                actual_global,
                kind.label()
            );
        } else {
            self.timeline_snap_hint = None;
            self.status_extra = format!(
                "曲线 · {label}={}  t={:.2}s",
                format_curve_value(actual_value),
                actual_global
            );
        }
    }

    fn apply_curve_handle_drag(
        &mut self,
        layout: &HostLayout,
        geom: &TimelineGeometry,
        pointer: [f32; 2],
        drag: &TimelineDrag,
    ) {
        let TimelineDrag::CurveHandle {
            clip_id,
            key_index,
            channel,
            is_out,
            clip_start_s,
        } = drag.clone()
        else {
            return;
        };
        let Some(clip) = self.clip_snapshot(clip_id) else {
            return;
        };
        let times = clip.kind.key_times();
        let (Some(&key_t), Some(key_v)) = (
            times.get(key_index),
            self.sequence.key_channel_value(clip_id, key_index, channel),
        ) else {
            return;
        };
        let (_, graph) = curve_editor_layout(geom, layout);
        let range = curve_value_range(&clip, channel);
        let pointer_time = time_at_x(geom, pointer[0], self.sequence.duration_s);
        let pointer_local = pointer_time - clip_start_s;
        let pointer_value = curve_y_to_value(graph, range, pointer[1]);
        let mut handle = self
            .sequence
            .key_handle(clip_id, key_index, channel)
            .unwrap_or([0.0; 4]);
        if is_out {
            let max_dt = if key_index + 1 < times.len() {
                (times[key_index + 1] - key_t - 0.01).max(0.02)
            } else {
                0.5
            };
            handle[2] = (pointer_local - key_t).clamp(0.02, max_dt);
            handle[3] = pointer_value - key_v;
        } else {
            let max_dt = if key_index > 0 {
                (key_t - times[key_index - 1] - 0.01).max(0.02)
            } else {
                0.5
            };
            handle[0] = (key_t - pointer_local).clamp(0.02, max_dt);
            handle[1] = pointer_value - key_v;
        }
        self.sequence
            .set_key_handle(clip_id, key_index, channel, handle);
        self.status_extra = format!(
            "曲线手柄 · {} 手柄 {:.2}s / {:+.1}",
            if is_out { "出" } else { "入" },
            if is_out { handle[2] } else { handle[0] },
            if is_out { handle[3] } else { handle[1] }
        );
    }

    fn handle_curve_press(
        &mut self,
        geom: &TimelineGeometry,
        layout: &HostLayout,
        input: &StudioInput,
    ) -> bool {
        let pointer = input.pointer;
        let s = layout.scale;
        let (top_bar, graph) = curve_editor_layout(geom, layout);
        if rect_contains(top_bar, pointer) {
            return false;
        }
        let Some(clip) = self.selected_curve_clip() else {
            return true;
        };
        if !rect_contains(graph, pointer) {
            return true;
        }
        let channel_count = clip.kind.channel_count().max(1);
        let channel = self.curve_channel.min(channel_count - 1);
        let range = curve_value_range(&clip, channel);
        let times = clip.kind.key_times();
        // Bezier handle knobs of selected keys take priority.
        for &(clip_id, key_index) in &self.selected_keys {
            if clip_id != clip.id || key_index >= times.len() {
                continue;
            }
            if self.sequence.key_interp(clip.id, key_index) != Some(KeyInterp::Bezier) {
                continue;
            }
            let Some(key_v) = self.sequence.key_channel_value(clip.id, key_index, channel) else {
                continue;
            };
            let (out, inn) = curve_handle_points(
                &self.sequence,
                clip.id,
                key_index,
                channel,
                times[key_index],
                key_v,
                &times,
            );
            for (is_out, point) in [(true, out), (false, inn)] {
                let Some(point) = point else {
                    continue;
                };
                let hx = time_to_x(geom, clip.start_s + point[0]);
                let hy = curve_value_to_y(graph, range, point[1]);
                if (pointer[0] - hx).abs() <= 8.0 * s && (pointer[1] - hy).abs() <= 8.0 * s {
                    self.selected_keys.clear();
                    self.selected_keys.push((clip.id, key_index));
                    self.sequence.select_clip(Some(clip.id));
                    self.timeline_drag = Some(TimelineDrag::CurveHandle {
                        clip_id: clip.id,
                        key_index,
                        channel,
                        is_out,
                        clip_start_s: clip.start_s,
                    });
                    return true;
                }
            }
        }
        // Nearest curve point.
        let mut best: Option<(f32, usize)> = None;
        for (index, &key_t) in times.iter().enumerate() {
            let Some(value) = self.sequence.key_channel_value(clip.id, index, channel) else {
                continue;
            };
            let x = time_to_x(geom, clip.start_s + key_t);
            let y = curve_value_to_y(graph, range, value);
            let distance = ((pointer[0] - x).powi(2) + (pointer[1] - y).powi(2)).sqrt();
            if distance <= 10.0 * s && best.is_none_or(|(best_d, _)| distance < best_d) {
                best = Some((distance, index));
            }
        }
        if let Some((_, key_index)) = best {
            if input.shift_down {
                if self.key_is_selected(clip.id, key_index) {
                    self.selected_keys
                        .retain(|&(cid, idx)| !(cid == clip.id && idx == key_index));
                } else {
                    self.selected_keys.push((clip.id, key_index));
                    self.normalize_selected_keys();
                }
                self.sequence.select_clip(Some(clip.id));
                return true;
            }
            self.selected_keys.clear();
            self.selected_keys.push((clip.id, key_index));
            self.sequence.select_clip(Some(clip.id));
            let key_t = times[key_index];
            let key_v = self
                .sequence
                .key_channel_value(clip.id, key_index, channel)
                .unwrap_or(0.0);
            self.timeline_drag = Some(TimelineDrag::CurvePoint {
                clip_id: clip.id,
                key_index,
                channel,
                clip_start_s: clip.start_s,
                press_time_s: time_at_x(geom, pointer[0], self.sequence.duration_s),
                press_value: curve_y_to_value(graph, range, pointer[1]),
                orig_local_s: key_t,
                orig_value: key_v,
            });
            self.status_extra = format!(
                "曲线 · {} = {}  t={:.2}s",
                clip.kind.channel_labels()[channel],
                format_curve_value(key_v),
                clip.start_s + key_t
            );
            return true;
        }
        // Empty graph area scrubs the playhead.
        self.selected_keys.clear();
        let time = time_at_x(geom, pointer[0], self.sequence.duration_s);
        self.sequence.seek(time);
        self.timeline_drag = Some(TimelineDrag::Playhead);
        true
    }

    fn snap_time(
        &self,
        raw_time: f32,
        threshold_s: f32,
        geom: &TimelineGeometry,
        exclude: &[(u64, usize)],
    ) -> (f32, Option<SnapKind>) {
        if !self.snap_enabled || !raw_time.is_finite() {
            return (raw_time, None);
        }
        let duration = self.sequence.duration_s.max(0.0);
        let threshold_s = threshold_s.max(0.0);
        let best = {
            let mut best: Option<(f32, f32, SnapKind)> = None;
            let mut consider = |candidate: f32, kind: SnapKind| {
                if !candidate.is_finite() {
                    return;
                }
                let candidate = candidate.clamp(0.0, duration);
                let distance = (candidate - raw_time).abs();
                if distance > threshold_s + 1.0e-6 {
                    return;
                }
                let replace = match best {
                    None => true,
                    Some((best_distance, _, best_kind)) => {
                        distance < best_distance - 1.0e-5
                            || ((distance - best_distance).abs() <= 1.0e-5
                                && kind.priority() < best_kind.priority())
                    }
                };
                if replace {
                    best = Some((distance, candidate, kind));
                }
            };
            if self.snap_playhead {
                consider(self.sequence.playhead_s, SnapKind::Playhead);
            }
            if self.snap_cursor
                && let Some(marker) = self.cursor_marker_s
            {
                consider(marker, SnapKind::Marker);
            }
            if self.snap_keyframes {
                for track in &self.sequence.tracks {
                    for clip in &track.clips {
                        for (index, key_time) in clip.kind.key_times().iter().enumerate() {
                            if exclude.contains(&(clip.id, index)) {
                                continue;
                            }
                            consider(clip.start_s + *key_time, SnapKind::Keyframe);
                        }
                    }
                }
            }
            if self.snap_grid {
                let step = timeline_grid_step(geom.view_span_s);
                if step > 0.0 {
                    consider((raw_time / step).round() * step, SnapKind::Grid);
                }
            }
            best
        };
        match best {
            Some((_, time_s, kind)) => (time_s, Some(kind)),
            None => (raw_time, None),
        }
    }

    fn marquee_select_keys(
        &mut self,
        geom: &TimelineGeometry,
        a: [f32; 2],
        b: [f32; 2],
        base: &[(u64, usize)],
    ) {
        let min_x = a[0].min(b[0]);
        let max_x = a[0].max(b[0]);
        let min_y = a[1].min(b[1]);
        let max_y = a[1].max(b[1]);
        let mut selection = base.to_vec();
        for (row, track) in self
            .sequence
            .tracks
            .iter()
            .take(geom.visible_tracks)
            .enumerate()
        {
            for clip in &track.clips {
                for (index, key_time) in clip.kind.key_times().iter().enumerate() {
                    let pos = key_screen_pos(geom, row, clip, *key_time);
                    if pos[0] >= min_x && pos[0] <= max_x && pos[1] >= min_y && pos[1] <= max_y {
                        selection.push((clip.id, index));
                    }
                }
            }
        }
        selection.sort_unstable();
        selection.dedup();
        self.selected_keys = selection;
    }

    fn timeline_menu_entries(&self, target: &TimelineMenuTarget) -> Vec<TimelineMenuEntry> {
        let selected = self.selected_keys.len();
        let total = self.total_key_count();
        let has_clip = self.sequence.selected_clip.is_some();
        let can_split = self.sequence.selected_clip().is_some_and(|clip| {
            let local = self.sequence.playhead_s - clip.start_s;
            local >= 0.1 && clip.duration_s - local >= 0.1
        });
        let can_add_key = self.sequence.selected_clip().is_some_and(|clip| {
            matches!(
                &clip.kind,
                ClipKind::Transform { .. } | ClipKind::Camera { .. }
            ) && self.sequence.playhead_s >= clip.start_s - 1.0e-4
                && self.sequence.playhead_s <= clip.end_s() + 1.0e-4
        });
        let entry =
            |action: Option<TimelineMenuAction>, label: String, enabled: bool| TimelineMenuEntry {
                action,
                label,
                enabled,
            };
        vec![
            entry(
                Some(TimelineMenuAction::DeleteKeys),
                format!("删除选中关键帧 ({selected})"),
                selected > 0,
            ),
            entry(
                Some(TimelineMenuAction::SelectAllKeys),
                format!("全选关键帧 ({total})"),
                total > 0,
            ),
            entry(
                Some(TimelineMenuAction::ClearKeySelection),
                format!("清空关键帧选择 ({selected})"),
                selected > 0,
            ),
            entry(None, String::new(), false),
            entry(
                Some(TimelineMenuAction::SplitClip),
                "分割剪辑".to_owned(),
                can_split,
            ),
            entry(
                Some(TimelineMenuAction::AddKeyframe),
                "在播放头处加关键帧".to_owned(),
                can_add_key,
            ),
            entry(
                Some(TimelineMenuAction::DuplicateClip),
                "复制剪辑".to_owned(),
                has_clip,
            ),
            entry(
                Some(TimelineMenuAction::DeleteClip),
                "删除剪辑".to_owned(),
                has_clip,
            ),
            entry(
                Some(TimelineMenuAction::RippleDeleteClip),
                "波纹删除剪辑".to_owned(),
                has_clip,
            ),
            entry(None, String::new(), false),
            entry(
                Some(TimelineMenuAction::SetPlayheadHere),
                format!("在 {:.2}s 设置播放头", target.time_s),
                true,
            ),
            entry(
                Some(TimelineMenuAction::SetCursorMarker),
                format!("在 {:.2}s 设置游标标记", target.time_s),
                true,
            ),
            entry(
                Some(TimelineMenuAction::ClearCursorMarker),
                if let Some(marker) = self.cursor_marker_s {
                    format!("清除游标标记 ({marker:.2}s)")
                } else {
                    "清除游标标记".to_owned()
                },
                self.cursor_marker_s.is_some(),
            ),
        ]
    }

    fn run_timeline_menu_action(&mut self, action: TimelineMenuAction, target_time_s: f32) {
        match action {
            TimelineMenuAction::DeleteKeys => {
                self.delete_selected_keyframes();
            }
            TimelineMenuAction::SelectAllKeys => {
                self.select_all_keyframes();
            }
            TimelineMenuAction::ClearKeySelection => {
                self.selected_keys.clear();
                self.status_extra = "已清空关键帧选择".to_owned();
            }
            TimelineMenuAction::SplitClip => {
                self.split_clip_at_playhead();
            }
            TimelineMenuAction::AddKeyframe => {
                self.add_keyframe_at_playhead();
            }
            TimelineMenuAction::DuplicateClip => {
                if !self.duplicate_selected_clip() {
                    self.status_extra = "先选中一个剪辑再复制".to_owned();
                }
            }
            TimelineMenuAction::DeleteClip => {
                if !self.delete_selected_clip() {
                    self.status_extra = "先选中一个剪辑再删除".to_owned();
                }
            }
            TimelineMenuAction::RippleDeleteClip => {
                let Some(clip) = self.sequence.selected_clip().cloned() else {
                    self.status_extra = "先选中一个剪辑再波纹删除".to_owned();
                    return;
                };
                let before = self.sequence.clone();
                if self.sequence.ripple_delete_clip(clip.id) {
                    self.push_sequence_before(before);
                    self.selected_keys.clear();
                    self.timeline_snap_hint = None;
                    self.status_extra = format!(
                        "波纹删除 {} · 后续剪辑前移 {:.2}s",
                        clip.name, clip.duration_s
                    );
                }
            }
            TimelineMenuAction::SetPlayheadHere => {
                let time_s = target_time_s.clamp(0.0, self.sequence.duration_s);
                self.sequence.seek(time_s);
                self.status_extra = format!("播放头已移动到 {:.2}s", self.sequence.playhead_s);
            }
            TimelineMenuAction::SetCursorMarker => {
                let time_s = target_time_s.clamp(0.0, self.sequence.duration_s);
                self.cursor_marker_s = Some(time_s);
                self.status_extra = format!("已设置游标标记 {:.2}s", time_s);
            }
            TimelineMenuAction::ClearCursorMarker => {
                self.cursor_marker_s = None;
                self.status_extra = "已清除游标标记".to_owned();
            }
        }
    }

    /// Embedded viewport window handle, when connected.
    pub fn viewport_hwnd(&self) -> Option<i64> {
        self.viewport_hwnd
    }

    /// Pid of the connected viewport process.
    pub fn viewport_pid(&self) -> Option<u32> {
        self.viewport_pid
    }

    /// Whether the viewport window is embedded.
    pub fn viewport_embedded(&self) -> bool {
        self.viewport_embedded
    }

    /// Marks the viewport as embedded (called by the host binary).
    pub fn set_viewport_embedded(&mut self, embedded: bool) {
        self.viewport_embedded = embedded;
    }

    /// Applies a viewport process event to the editor state.
    pub fn handle_viewport_event(&mut self, event: ViewportEvent) {
        match event {
            ViewportEvent::Ready { hwnd, pid } => {
                self.viewport_hwnd = Some(hwnd);
                self.viewport_pid = Some(pid);
                self.status_extra = format!("3D 视口进程已连接 · PID {pid}");
            }
            ViewportEvent::SelectActor { id } => {
                self.studio.select_actor_by_id(id);
            }
            ViewportEvent::ActorMoved { id, position_mm } => {
                self.studio.set_actor_position(id, position_mm);
            }
            ViewportEvent::CameraChanged { camera } => {
                self.studio.set_camera_viewport(camera);
            }
            ViewportEvent::WheelScale { factor } => {
                self.studio.scale_selected_actor(factor);
            }
            ViewportEvent::Key { code } => {
                self.handle_shortcut(&code, false);
            }
            ViewportEvent::Error { message } => {
                self.status_extra = format!("视口: {message}");
            }
        }
    }

    /// Handles an editor shortcut shared by host and viewport keyboard input.
    pub fn handle_shortcut(&mut self, code: &str, ctrl: bool) -> bool {
        match code {
            "KeyQ" if !ctrl => {
                self.studio.rotate_selected_actor(-15.0);
                true
            }
            "KeyE" if !ctrl => {
                self.studio.rotate_selected_actor(15.0);
                true
            }
            "KeyF" if !ctrl => self.studio.focus_selected_actor(),
            "KeyR" if !ctrl => {
                self.studio.reset_camera();
                true
            }
            "Space" if !ctrl => {
                self.sequence.toggle_play();
                true
            }
            "Delete" if !ctrl => {
                if !self.selected_keys.is_empty() {
                    self.delete_selected_keyframes();
                    true
                } else {
                    self.studio.delete_selected_actor()
                }
            }
            "KeyD" if ctrl => self.studio.duplicate_selected_actor(),
            "KeyZ" if ctrl => self.undo_sequence(),
            "KeyY" if ctrl => self.redo_sequence(),
            "KeyS" if ctrl => match self.save_sequence() {
                Ok(_) => true,
                Err(error) => {
                    self.status_extra = format!("时间线保存失败: {error}");
                    true
                }
            },
            "KeyO" if ctrl => match self.load_sequence() {
                Ok(()) => true,
                Err(error) => {
                    self.status_extra = format!("时间线读取失败: {error}");
                    true
                }
            },
            "Tab" if !ctrl => {
                self.studio.toggle_mode();
                true
            }
            _ => false,
        }
    }

    /// Advances sequence playback + action motion; returns whether the
    /// sequence changed and the sampled pose should be applied.
    pub fn advance(&mut self, dt_s: f32) -> bool {
        self.studio.advance_actions(dt_s);
        let moved = self.sequence.advance(dt_s);
        if moved {
            let playhead = self.sequence.playhead_s;
            if playhead < self.timeline_view_start_s
                || playhead > self.timeline_view_start_s + self.timeline_view_span_s
            {
                let total = self.sequence.duration_s.max(0.25);
                self.timeline_view_start_s =
                    (playhead - self.timeline_view_span_s * 0.1).clamp(0.0, total);
                self.clamp_timeline_view();
            }
        }
        if self.timeline_drag.is_none() {
            let mut clear = false;
            if let Some(hint) = self.timeline_snap_hint.as_mut() {
                hint.ttl_s -= dt_s.max(0.0);
                clear = hint.ttl_s <= 0.0;
            }
            if clear {
                self.timeline_snap_hint = None;
            }
        }
        moved || self.sequence.take_dirty()
    }

    /// Applies the current sequence sample to the studio state (skeletal
    /// clock, actor transforms, camera).
    pub fn apply_sequence(&mut self) {
        let sample = self.sequence.sample();
        if let Some(blend) = sample.skeleton_blend {
            let mut times_s = [0.0f32; 4];
            let mut weights = [0.0f32; 4];
            for (slot, pose) in blend.active_poses().iter().enumerate() {
                times_s[slot] = pose.time_s;
                weights[slot] = pose.weight;
            }
            self.studio.set_animation_blend_poses(
                blend.actor_id,
                times_s,
                weights,
                blend.pose_count,
            );
        } else if let Some((_actor, time)) = sample.skeleton {
            self.studio.set_animation_clock(time);
        } else if self.sequence.playing {
            self.studio.set_animation_clock(0.0);
        }
        for transform in sample.transforms {
            self.studio.set_actor_transform(
                transform.actor_id,
                transform.position_mm,
                transform.yaw_deg,
                transform.scale,
            );
        }
        if let Some(camera) = sample.camera {
            self.studio.set_camera_viewport(camera);
        }
    }

    fn chrome_layout(&self, layout: &HostLayout) -> StageLayout {
        StageLayout {
            width: layout.width,
            height: layout.height,
            scale: layout.scale,
            top_bar: layout.top_bar,
            left: layout.assets,
            right: layout.inspector,
            bottom: [0.0; 4],
        }
    }

    /// Paints the host editor UI into `ctx` (the viewport content rectangle is
    /// covered by the embedded child window; the host only draws its frame).
    pub fn paint(
        &mut self,
        ctx: &mut PaintCtx<'_>,
        layout: &HostLayout,
        input: &StudioInput,
        images: &mut Vec<UiImage>,
    ) {
        ctx.active = self.active;
        if input.focus_lost {
            self.timeline_drag = None;
            self.timeline_drag_recorded = false;
            self.timeline_menu = None;
            self.timeline_snap_hint = None;
        }
        let chrome = self.chrome_layout(layout);
        if input.pressed {
            self.studio.set_search_focus(rect_contains(
                crate::studio::search_box_rect(&chrome),
                input.pointer,
            ));
        }
        self.studio.paint_host_chrome(ctx, &chrome, images, input);
        if let Some(asset_id) = self.studio.take_video_add_request() {
            self.add_video_asset_to_timeline(&asset_id);
        }
        if self.studio.mode() == crate::studio::EditorMode::Exhibit {
            self.paint_exhibit_frame(ctx, layout, input, images);
        } else {
            self.paint_viewport_frame(ctx, layout);
        }
        self.handle_timeline_pointer(ctx, layout, input);
        self.paint_timeline(ctx, layout, input, images);
        if input.released || input.focus_lost {
            ctx.active = None;
            self.timeline_drag = None;
            self.timeline_drag_recorded = false;
            if let Some(hint) = self.timeline_snap_hint.as_mut() {
                hint.ttl_s = 1.5;
            }
        }
        self.active = ctx.active;
    }

    fn paint_exhibit_frame(
        &mut self,
        ctx: &mut PaintCtx<'_>,
        layout: &HostLayout,
        input: &StudioInput,
        images: &mut Vec<UiImage>,
    ) {
        let s = layout.scale;
        let frame = layout.viewport_frame;
        StudioState::paint_panel_backdrop(ctx, frame, s);
        let [x, y, w, _h] = frame;
        let header_h = 24.0 * s;
        let title_clip_w = (w * 0.52 - 12.0 * s).max(30.0 * s);
        let full_title = if ctx.has_font {
            "展馆 Exhibits · 图标 / 组件 / 音频 / 材质 / 动效 / 3D"
        } else {
            "EXHIBIT HALL · ICONS / COMPONENTS / AUDIO / MATERIALS"
        };
        let short_title = if ctx.has_font {
            "展馆 Exhibits"
        } else {
            "EXHIBIT HALL"
        };
        let title = if ctx.measure(full_title, 11.5 * s) <= title_clip_w {
            full_title
        } else {
            short_title
        };
        let title_px = if ctx.measure(title, 11.5 * s) <= title_clip_w {
            11.5 * s
        } else {
            (11.5 * s * title_clip_w / ctx.measure(title, 11.5 * s).max(1.0)).max(8.0 * s)
        };
        ctx.draw_text_clipped(
            x + 18.0 * s,
            y + (header_h - title_px * 1.25) * 0.5 + 1.0 * s,
            title_px,
            EDITOR_TEXT,
            title,
            [x, y, title_clip_w, header_h],
        );
        let selected = self
            .studio
            .hall()
            .selected_item()
            .map(|item| format!("{} · {}", item.category.label_cn(), item.name_cn));
        let status = selected.unwrap_or_else(|| {
            if self.studio.hall().status.is_empty() {
                "展馆 · 左侧选展品，中间预览，右侧调参".to_owned()
            } else {
                self.studio.hall().status.clone()
            }
        });
        let status_clip = [
            x + w * 0.52,
            y,
            (w * 0.48 - 24.0 * s).max(20.0 * s),
            header_h,
        ];
        let status = crate::studio_ui::ellipsize(ctx, &status, 9.5 * s, status_clip[2]);
        let sw = ctx.measure(&status, 9.5 * s);
        ctx.draw_text_clipped(
            status_clip[0] + (status_clip[2] - sw).max(0.0),
            y + (header_h - 9.5 * s * 1.25) * 0.5 + 1.0 * s,
            9.5 * s,
            EDITOR_DIM,
            &status,
            status_clip,
        );
        self.studio
            .paint_hall_stage(ctx, layout.viewport_content, input, images);
    }

    fn paint_viewport_frame(&self, ctx: &mut PaintCtx<'_>, layout: &HostLayout) {
        let s = layout.scale;
        let frame = layout.viewport_frame;
        StudioState::paint_panel_backdrop(ctx, frame, s);
        let [x, y, w, _h] = frame;
        let header_h = 24.0 * s;
        let title_clip_w = (w * 0.56 - 12.0 * s).max(30.0 * s);
        let full_title = if ctx.has_font {
            "场景视口 Scene Viewport · 独立渲染进程"
        } else {
            "SCENE VIEWPORT · SEPARATE RENDER PROCESS"
        };
        let short_title = if ctx.has_font {
            "3D 视口 · 独立渲染进程"
        } else {
            "3D VIEWPORT · SEPARATE PROCESS"
        };
        let title = if ctx.measure(full_title, 11.5 * s) <= title_clip_w {
            full_title
        } else {
            short_title
        };
        let title_px = if ctx.measure(title, 11.5 * s) <= title_clip_w {
            11.5 * s
        } else {
            (11.5 * s * title_clip_w / ctx.measure(title, 11.5 * s).max(1.0)).max(8.0 * s)
        };
        ctx.draw_text_clipped(
            x + 18.0 * s,
            y + (header_h - title_px * 1.25) * 0.5 + 1.0 * s,
            title_px,
            EDITOR_TEXT,
            title,
            [x, y, title_clip_w, header_h],
        );
        let status = if !self.studio.search_query().is_empty() {
            format!("搜索: {}", self.studio.search_query())
        } else if !self.status_extra.is_empty() {
            self.status_extra.clone()
        } else if self.studio.status().is_empty() {
            "就绪".to_owned()
        } else {
            self.studio.status().to_owned()
        };
        let status_clip = [
            x + w * 0.56,
            y,
            (w * 0.44 - 24.0 * s).max(20.0 * s),
            header_h,
        ];
        let status = crate::studio_ui::ellipsize(ctx, &status, 9.5 * s, status_clip[2]);
        let sw = ctx.measure(&status, 9.5 * s);
        ctx.draw_text_clipped(
            status_clip[0] + (status_clip[2] - sw).max(0.0),
            y + (header_h - 9.5 * s * 1.25) * 0.5 + 1.0 * s,
            9.5 * s,
            EDITOR_DIM,
            &status,
            status_clip,
        );
        if self.viewport_hwnd.is_none() {
            let [cx, cy, cw, ch] = layout.viewport_content;
            let msg = if ctx.has_font {
                "正在启动 3D 视口进程 (trit-studio-viewport)…"
            } else {
                "STARTING 3D VIEWPORT PROCESS..."
            };
            let mw = ctx.measure(msg, 12.0 * s);
            ctx.draw_text_clipped(
                cx + (cw - mw).max(0.0) * 0.5,
                cy + ch * 0.46,
                12.0 * s,
                EDITOR_DIM,
                msg,
                [cx, cy, cw, ch],
            );
        }
    }

    fn timeline_context_target(
        &mut self,
        geom: &TimelineGeometry,
        pointer: [f32; 2],
        duration: f32,
        over_ruler: bool,
        over_lanes: bool,
        over_track_headers: bool,
    ) -> Option<TimelineMenuTarget> {
        if !(over_ruler || over_lanes || over_track_headers) {
            return None;
        }
        let mut time_s = if over_ruler || over_lanes {
            time_at_x(geom, pointer[0], duration)
        } else {
            self.sequence.playhead_s
        };
        if over_lanes && pointer[1] >= geom.tracks_y {
            let row = ((pointer[1] - geom.tracks_y) / geom.track_h.max(1.0)).floor() as usize;
            let mut hit_clip: Option<u64> = None;
            let mut hit_key: Option<usize> = None;
            let mut hit_start = 0.0_f32;
            if let Some(track) = self.sequence.tracks.get(row) {
                for clip in track.clips.iter().rev() {
                    let rect = clip_rect(geom, row, clip, duration);
                    if rect_contains(rect, pointer) {
                        hit_clip = Some(clip.id);
                        hit_start = clip.start_s;
                        for (index, key_time) in clip.kind.key_times().iter().enumerate() {
                            let pos = key_screen_pos(geom, row, clip, *key_time);
                            if (pointer[0] - pos[0]).abs() <= 7.0 * geom.scale
                                && (pointer[1] - pos[1]).abs() <= 9.0 * geom.scale
                            {
                                hit_key = Some(index);
                            }
                        }
                        break;
                    }
                }
            }
            if let Some(clip_id) = hit_clip {
                self.sequence.select_clip(Some(clip_id));
                if let Some(index) = hit_key {
                    if !self.key_is_selected(clip_id, index) {
                        self.selected_keys.clear();
                        self.selected_keys.push((clip_id, index));
                    }
                    if let Some(local) = self.sequence.key_local_time(clip_id, index) {
                        time_s = hit_start + local;
                    }
                }
            }
        }
        Some(TimelineMenuTarget {
            anchor: pointer,
            time_s,
        })
    }

    fn handle_timeline_pointer(
        &mut self,
        ctx: &mut PaintCtx<'_>,
        layout: &HostLayout,
        input: &StudioInput,
    ) {
        let duration = self.sequence.duration_s;
        let geom = timeline_geometry(
            layout,
            self.sequence.tracks.len(),
            self.timeline_view_start_s,
            self.timeline_view_span_s,
            duration,
        );
        let pointer = input.pointer;
        let over_header = rect_contains(geom.header, pointer);
        let over_ruler = rect_contains(geom.ruler, pointer) && !over_header;
        let over_lanes = rect_contains(geom.lanes, pointer) && !over_header;
        let over_track_headers = rect_contains(geom.track_headers, pointer) && !over_header;

        // The context menu captures pointer input while it is open.
        if let Some(target) = self.timeline_menu.clone() {
            if input.right_pressed {
                self.timeline_menu = None;
                ctx.claimed = true;
                ctx.active = None;
                return;
            }
            if input.pressed {
                let entries = self.timeline_menu_entries(&target);
                let (_, rects) = timeline_menu_layout(layout, target.anchor, &entries);
                let mut chosen = None;
                for (entry, rect) in entries.iter().zip(rects.iter()) {
                    if entry.enabled && entry.action.is_some() && rect_contains(*rect, pointer) {
                        chosen = entry.action;
                        break;
                    }
                }
                self.timeline_menu = None;
                ctx.claimed = true;
                ctx.active = None;
                if let Some(action) = chosen {
                    self.run_timeline_menu_action(action, target.time_s);
                }
                return;
            }
            if input.wheel.abs() > 1.0e-4 {
                self.timeline_menu = None;
                ctx.claimed = true;
                return;
            }
            return;
        }

        // Right click in the ruler/lanes/track headers opens the context menu.
        if input.right_pressed {
            if let Some(target) = self.timeline_context_target(
                &geom,
                pointer,
                duration,
                over_ruler,
                over_lanes,
                over_track_headers,
            ) {
                self.timeline_drag = None;
                self.timeline_drag_recorded = false;
                self.timeline_menu = Some(target);
                ctx.claimed = true;
                ctx.active = None;
            }
            return;
        }

        // Wheel over the ruler/lanes pans the view; Ctrl+wheel zooms around
        // the pointer time.
        if (over_ruler || over_lanes) && input.wheel.abs() > 1.0e-4 {
            if input.ctrl_down {
                let anchor = time_at_x(&geom, pointer[0], duration);
                let factor = if input.wheel > 0.0 { 0.82 } else { 1.0 / 0.82 };
                self.zoom_timeline(factor, anchor);
            } else {
                let direction = if input.wheel > 0.0 { -1.0 } else { 1.0 };
                let delta = direction * self.timeline_view_span_s * 0.15;
                self.pan_timeline(delta);
            }
            self.announce_timeline_view();
            return;
        }

        // Release of a pending marquee/empty-lane click.
        if input.released
            && let Some(TimelineDrag::BoxSelect {
                anchor_pointer,
                additive,
                ..
            }) = self.timeline_drag.clone()
        {
            let moved = (pointer[0] - anchor_pointer[0]).abs() > 3.0
                || (pointer[1] - anchor_pointer[1]).abs() > 3.0;
            if !moved {
                let time = time_at_x(&geom, anchor_pointer[0], duration);
                self.sequence.select_clip(None);
                if !additive {
                    self.selected_keys.clear();
                }
                self.sequence.seek(time);
                self.status_extra = format!("播放头 {:.2}s", self.sequence.playhead_s);
            } else {
                self.status_extra = format!("框选: 已选 {} 个关键帧", self.selected_keys.len());
            }
            self.timeline_drag = None;
            self.timeline_drag_recorded = false;
            return;
        }

        if input.pressed && (over_ruler || over_lanes || over_track_headers) {
            self.timeline_drag = None;
            self.timeline_drag_recorded = false;
            self.timeline_press_pointer = pointer;
            self.timeline_snap_hint = None;
            let time = time_at_x(&geom, pointer[0], duration);
            if self.curve_mode {
                if over_track_headers {
                    return;
                }
                if over_ruler {
                    self.timeline_drag = Some(TimelineDrag::Playhead);
                    self.sequence.seek(time);
                    return;
                }
                if over_lanes {
                    let _ = self.handle_curve_press(&geom, layout, input);
                }
                return;
            }
            if over_track_headers {
                let row = ((pointer[1] - geom.tracks_y) / geom.track_h.max(1.0)).floor() as usize;
                if let Some(track) = self.sequence.tracks.get(row)
                    && let Some(first) = track.clips.first()
                {
                    self.sequence.select_clip(Some(first.id));
                }
                self.selected_keys.clear();
                return;
            }
            if over_lanes && pointer[1] >= geom.tracks_y {
                let row = ((pointer[1] - geom.tracks_y) / geom.track_h.max(1.0)).floor() as usize;
                let row_top = geom.tracks_y + row as f32 * geom.track_h;
                let row_bottom = row_top + geom.track_h;
                if self.edit_tool == EditTool::Roll
                    && pointer[1] >= row_top
                    && pointer[1] <= row_bottom
                    && let Some(track) = self.sequence.tracks.get(row)
                {
                    let mut hit_cut: Option<(u64, u64, f32)> = None;
                    for pair in track.clips.windows(2) {
                        let left = &pair[0];
                        let right = &pair[1];
                        if (left.end_s() - right.start_s).abs() <= 0.02 {
                            let cut_x = time_to_x(&geom, right.start_s);
                            if (pointer[0] - cut_x).abs() <= 8.0 * geom.scale {
                                hit_cut = Some((left.id, right.id, right.start_s));
                                break;
                            }
                        }
                    }
                    if let Some((left_id, right_id, cut_s)) = hit_cut {
                        self.sequence.select_clip(Some(left_id));
                        self.selected_keys.clear();
                        self.timeline_drag = Some(TimelineDrag::RollTrim {
                            left_id,
                            right_id,
                            base: Box::new(self.sequence.clone()),
                            press_time_s: time,
                        });
                        self.status_extra = format!("滚动剪辑 · 拖动 {cut_s:.2}s 接缝");
                        return;
                    }
                }
                let mut hit_clip: Option<u64> = None;
                let mut hit_key: Option<usize> = None;
                let mut hit_trim = false;
                let mut hit_start = 0.0_f32;
                let mut hit_key_local = 0.0_f32;
                if let Some(track) = self.sequence.tracks.get(row) {
                    for clip in track.clips.iter().rev() {
                        let rect = clip_rect(&geom, row, clip, duration);
                        if rect_contains(rect, pointer) {
                            hit_clip = Some(clip.id);
                            hit_start = clip.start_s;
                            hit_trim = rect[0] + rect[2] - pointer[0] <= 7.0 * geom.scale;
                            if !hit_trim {
                                for (index, key_time) in clip.kind.key_times().iter().enumerate() {
                                    let kx =
                                        rect[0] + (key_time / clip.duration_s.max(0.01)) * rect[2];
                                    let ky = rect[1] + rect[3] * 0.62;
                                    if (pointer[0] - kx).abs() <= 7.0 * geom.scale
                                        && (pointer[1] - ky).abs() <= 9.0 * geom.scale
                                    {
                                        hit_key = Some(index);
                                        hit_key_local = *key_time;
                                    }
                                }
                            }
                            break;
                        }
                    }
                }
                if let Some(clip_id) = hit_clip {
                    // Slip tool: dragging a clip body shifts its source content
                    // in place (skeleton source offset / keyframe headroom).
                    if self.edit_tool == EditTool::Slip && !hit_trim && !input.shift_down {
                        self.sequence.select_clip(Some(clip_id));
                        self.selected_keys.clear();
                        self.timeline_drag = Some(TimelineDrag::ClipSlip {
                            clip_id,
                            base: Box::new(self.sequence.clone()),
                            press_time_s: time,
                        });
                        self.status_extra = "滑移剪辑 · 左右拖动改变源内容".to_owned();
                        return;
                    }
                    // Slide tool: dragging a clip body moves it while abutting
                    // neighbours absorb the move (prev grows, next trims).
                    if self.edit_tool == EditTool::Slide && !hit_trim && !input.shift_down {
                        self.sequence.select_clip(Some(clip_id));
                        self.selected_keys.clear();
                        let can_slide = self.slide_chain_ready(clip_id);
                        self.timeline_drag = Some(TimelineDrag::ClipSlide {
                            clip_id,
                            base: Box::new(self.sequence.clone()),
                            press_time_s: time,
                        });
                        self.status_extra = if can_slide {
                            "滑动剪辑 · 左右拖动移动剪辑并推拉相邻剪辑".to_owned()
                        } else {
                            "滑动剪辑 · 需要前后紧贴的相邻剪辑".to_owned()
                        };
                        return;
                    }
                    // Shift + Ripple tool on the right edge ripples every track.
                    if hit_trim && self.edit_tool == EditTool::Ripple && input.shift_down {
                        self.sequence.select_clip(Some(clip_id));
                        self.selected_keys.clear();
                        let base_end_s = self
                            .sequence
                            .find_clip(clip_id)
                            .and_then(|(track, clip)| self.sequence.tracks[track].clips.get(clip))
                            .map(|clip| clip.end_s())
                            .unwrap_or(0.0);
                        self.timeline_drag = Some(TimelineDrag::ClipRipple {
                            clip_id,
                            base_end_s,
                            all_tracks: true,
                        });
                        self.status_extra =
                            "波纹剪辑 · 全轨 · 拖动右边缘并联动所有轨道后续片段".to_owned();
                        return;
                    }
                    // Shift+click on a keyframe toggles it in the multi-selection.
                    if input.shift_down
                        && let Some(key_index) = hit_key
                    {
                        let now_selected = if self.key_is_selected(clip_id, key_index) {
                            self.selected_keys
                                .retain(|&(cid, idx)| !(cid == clip_id && idx == key_index));
                            false
                        } else {
                            self.selected_keys.push((clip_id, key_index));
                            self.normalize_selected_keys();
                            true
                        };
                        self.sequence.select_clip(Some(clip_id));
                        self.status_extra = format!(
                            "{}关键帧 · 已选 {} 个",
                            if now_selected { "加选" } else { "取消" },
                            self.selected_keys.len()
                        );
                        return;
                    }
                    // Shift+drag anywhere on the lanes starts an additive marquee.
                    if input.shift_down && hit_key.is_none() {
                        self.timeline_drag = Some(TimelineDrag::BoxSelect {
                            anchor_pointer: pointer,
                            additive: true,
                            base_selection: self.selected_keys.clone(),
                        });
                        return;
                    }
                    if let Some(key_index) = hit_key {
                        let already = self.key_is_selected(clip_id, key_index);
                        let originals: Vec<(u64, usize, f32)> =
                            if already && self.selected_keys.len() > 1 {
                                self.selected_keys
                                    .iter()
                                    .filter_map(|&(cid, idx)| {
                                        self.sequence
                                            .key_local_time(cid, idx)
                                            .map(|local| (cid, idx, local))
                                    })
                                    .collect()
                            } else {
                                self.selected_keys.clear();
                                self.selected_keys.push((clip_id, key_index));
                                vec![(clip_id, key_index, hit_key_local)]
                            };
                        if originals.is_empty() {
                            return;
                        }
                        self.sequence.select_clip(Some(clip_id));
                        self.timeline_drag = Some(TimelineDrag::Keyframes {
                            anchor_original_timeline_s: hit_start + hit_key_local,
                            press_time_s: time,
                            originals,
                        });
                        return;
                    }
                    self.sequence.select_clip(Some(clip_id));
                    self.selected_keys.clear();
                    if hit_trim && self.edit_tool == EditTool::Ripple {
                        let base_end_s = self
                            .sequence
                            .find_clip(clip_id)
                            .and_then(|(track, clip)| self.sequence.tracks[track].clips.get(clip))
                            .map(|clip| clip.end_s())
                            .unwrap_or(0.0);
                        self.timeline_drag = Some(TimelineDrag::ClipRipple {
                            clip_id,
                            base_end_s,
                            all_tracks: false,
                        });
                        self.status_extra =
                            "波纹剪辑 · 拖动右边缘并联动后续片段（Shift 联动全轨）".to_owned();
                    } else if hit_trim {
                        self.timeline_drag = Some(TimelineDrag::ClipTrim { clip_id });
                    } else {
                        self.timeline_drag = Some(TimelineDrag::ClipMove {
                            clip_id,
                            grab_offset_s: time - hit_start,
                        });
                    }
                    return;
                }
                // Empty lane: drag box-selects keyframes; a plain click scrubs
                // the playhead on release.
                let additive = input.shift_down;
                let base_selection = if additive {
                    self.selected_keys.clone()
                } else {
                    Vec::new()
                };
                if !additive {
                    self.selected_keys.clear();
                }
                self.timeline_drag = Some(TimelineDrag::BoxSelect {
                    anchor_pointer: pointer,
                    additive,
                    base_selection,
                });
                return;
            }
            if over_ruler {
                self.selected_keys.clear();
            }
            self.timeline_drag = Some(TimelineDrag::Playhead);
            self.sequence.seek(time);
            return;
        }

        if input.down
            && let Some(drag) = self.timeline_drag.clone()
        {
            let time = time_at_x(&geom, pointer[0], duration);
            if matches!(drag, TimelineDrag::Playhead) {
                self.sequence.seek(time);
                return;
            }
            if let TimelineDrag::BoxSelect {
                anchor_pointer,
                base_selection,
                ..
            } = drag
            {
                let moved = (pointer[0] - anchor_pointer[0]).abs() > 1.0
                    || (pointer[1] - anchor_pointer[1]).abs() > 1.0;
                if moved {
                    self.marquee_select_keys(&geom, anchor_pointer, pointer, &base_selection);
                    self.status_extra = format!("框选: 已选 {} 个关键帧", self.selected_keys.len());
                }
                return;
            }
            // One undo snapshot per drag, recorded on the first real movement
            // so plain clicks never pollute the undo stack.
            if !self.timeline_drag_recorded {
                let moved = (pointer[0] - self.timeline_press_pointer[0]).abs() > 0.5
                    || (pointer[1] - self.timeline_press_pointer[1]).abs() > 0.5;
                if !moved {
                    return;
                }
                self.push_sequence_snapshot();
                self.timeline_drag_recorded = true;
            }
            match drag {
                TimelineDrag::Playhead | TimelineDrag::BoxSelect { .. } => {}
                TimelineDrag::CurvePoint { .. } => {
                    self.apply_curve_point_drag(layout, &geom, pointer, &drag);
                }
                TimelineDrag::CurveHandle { .. } => {
                    self.apply_curve_handle_drag(layout, &geom, pointer, &drag);
                }
                TimelineDrag::ClipMove {
                    clip_id,
                    grab_offset_s,
                } => {
                    self.sequence.move_clip(clip_id, time - grab_offset_s);
                }
                TimelineDrag::ClipTrim { clip_id } => {
                    self.sequence.trim_clip_end(clip_id, time);
                }
                TimelineDrag::ClipRipple {
                    clip_id,
                    base_end_s,
                    all_tracks,
                } => {
                    if all_tracks {
                        let _ = self.sequence.ripple_trim_clip_all_tracks(clip_id, time);
                    } else {
                        let _ = self.sequence.ripple_trim_clip_end(clip_id, time);
                    }
                    let end = self
                        .sequence
                        .find_clip(clip_id)
                        .and_then(|(track, clip)| self.sequence.tracks[track].clips.get(clip))
                        .map(|clip| clip.end_s())
                        .unwrap_or(base_end_s);
                    self.status_extra = format!(
                        "波纹剪辑 · {}结束 {:.2}s ({:+.2}s)",
                        if all_tracks { "全轨 " } else { "" },
                        end,
                        end - base_end_s
                    );
                }
                TimelineDrag::ClipSlide {
                    clip_id,
                    base,
                    press_time_s,
                } => {
                    self.sequence = (*base).clone();
                    let applied = self.sequence.slide_clip(clip_id, time - press_time_s);
                    if applied.abs() < 1.0e-6 {
                        self.status_extra = if self.slide_chain_ready(clip_id) {
                            "滑动剪辑 · 相邻剪辑已到源长度边界".to_owned()
                        } else {
                            "滑动剪辑 · 需要前后紧贴的相邻剪辑".to_owned()
                        };
                    } else {
                        let start = self
                            .sequence
                            .find_clip(clip_id)
                            .and_then(|(track, clip)| self.sequence.tracks[track].clips.get(clip))
                            .map(|clip| clip.start_s)
                            .unwrap_or(0.0);
                        self.status_extra =
                            format!("滑动剪辑 · 起点 {:.2}s ({:+.2}s)", start, applied);
                    }
                }
                TimelineDrag::RollTrim {
                    left_id,
                    right_id,
                    base,
                    press_time_s,
                } => {
                    self.sequence = (*base).clone();
                    let applied = self
                        .sequence
                        .roll_cut(left_id, right_id, time - press_time_s);
                    let cut = self
                        .sequence
                        .find_clip(right_id)
                        .and_then(|(track, clip)| self.sequence.tracks[track].clips.get(clip))
                        .map(|clip| clip.start_s)
                        .unwrap_or(0.0);
                    self.status_extra = format!("滚动剪辑 · 接缝 {:.2}s ({:+.2}s)", cut, applied);
                }
                TimelineDrag::ClipSlip {
                    clip_id,
                    base,
                    press_time_s,
                } => {
                    self.sequence = (*base).clone();
                    let applied = self.sequence.slip_clip(clip_id, time - press_time_s);
                    self.status_extra = match self.sequence.clip_source_in(clip_id) {
                        Some(offset) => {
                            format!("滑移剪辑 · 源偏移 {:.2}s ({:+.2}s)", offset, applied)
                        }
                        None => format!("滑移剪辑 · 内容 {:+.2}s", applied),
                    };
                }
                TimelineDrag::Keyframes {
                    anchor_original_timeline_s,
                    press_time_s,
                    originals,
                } => {
                    let raw_anchor = anchor_original_timeline_s + (time - press_time_s);
                    let threshold = snap_threshold_s(&geom);
                    let excluded: Vec<(u64, usize)> = originals
                        .iter()
                        .map(|&(clip_id, key_index, _)| (clip_id, key_index))
                        .collect();
                    let (snapped_time, snap_kind) =
                        self.snap_time(raw_anchor, threshold, &geom, &excluded);
                    let desired_delta = snapped_time - anchor_original_timeline_s;
                    if let Some(applied) = self
                        .sequence
                        .apply_keyframe_group_delta(&originals, desired_delta)
                    {
                        let final_anchor = anchor_original_timeline_s + applied;
                        if let Some(kind) = snap_kind
                            && (final_anchor - snapped_time).abs() <= 1.0e-3
                        {
                            let label = format!("吸附 · {} {:.2}s", kind.label(), snapped_time);
                            self.timeline_snap_hint = Some(SnapHint {
                                time_s: snapped_time,
                                label,
                                ttl_s: 999.0,
                            });
                            self.status_extra = format!(
                                "移动 {} 个关键帧 · 吸附 {}",
                                originals.len(),
                                kind.label()
                            );
                        } else {
                            self.timeline_snap_hint = None;
                            self.status_extra =
                                format!("移动 {} 个关键帧 ({:+.2}s)", originals.len(), applied);
                        }
                    }
                }
            }
        }
    }

    fn paint_timeline(
        &mut self,
        ctx: &mut PaintCtx<'_>,
        layout: &HostLayout,
        input: &StudioInput,
        images: &mut Vec<UiImage>,
    ) {
        let s = layout.scale;
        let has_font = ctx.has_font;
        StudioState::paint_panel_backdrop(ctx, layout.timeline, s);
        let ticks = self.sequence.tracks.len();
        let geom = timeline_geometry(
            layout,
            ticks,
            self.timeline_view_start_s,
            self.timeline_view_span_s,
            self.sequence.duration_s,
        );
        let duration = self.sequence.duration_s.max(0.01);
        let selected_keys = self.selected_keys.clone();

        // Header row 1: title, transport, timecode. Row 2: edit tools.
        let [hx, hy, hw, _hh] = geom.header;
        let row1_h = (23.0 * s).max(17.0);
        ctx.ui.rounded_rect(
            [
                hx + 2.0 * s,
                hy + (row1_h - 12.0 * s) * 0.5,
                3.0 * s,
                12.0 * s,
            ],
            1.5 * s,
            ACCENT,
        );
        ctx.draw_text(
            hx + 10.0 * s,
            hy + (row1_h - 13.0 * s * 1.25) * 0.5,
            13.0 * s,
            [0.98, 0.99, 1.0, 1.0],
            if has_font {
                "动画组 Animation Sequencer"
            } else {
                "ANIMATION SEQUENCER"
            },
        );
        let bh = (21.0 * s).max(16.0);
        let by = hy + (row1_h - bh) * 0.5;
        let mut bx = hx + 194.0 * s;
        if ctx.button(0x900, [bx, by, 30.0 * s, bh], "|<", false, 10.0 * s) {
            self.sequence.stop();
        }
        bx += 34.0 * s;
        let playing = self.sequence.playing;
        if ctx.button(
            0x901,
            [bx, by, 52.0 * s, bh],
            if has_font {
                if playing { "暂停" } else { "播放" }
            } else if playing {
                "PAUSE"
            } else {
                "PLAY"
            },
            playing,
            10.5 * s,
        ) {
            self.sequence.toggle_play();
        }
        bx += 56.0 * s;
        let looped = self.sequence.looped;
        if ctx.button(
            0x902,
            [bx, by, 44.0 * s, bh],
            if has_font { "循环" } else { "LOOP" },
            looped,
            10.5 * s,
        ) {
            self.push_sequence_snapshot();
            self.sequence.looped = !looped;
            self.sequence.mark_dirty();
        }
        bx += 48.0 * s;
        let speed_now = self.sequence.speed;
        for (index, speed) in [0.5_f32, 1.0, 2.0].into_iter().enumerate() {
            let label = format!("{speed:.1}x");
            if ctx.button(
                0x903 + index as u32,
                [bx, by, 32.0 * s, bh],
                &label,
                (speed_now - speed).abs() < 0.01,
                9.8 * s,
            ) {
                self.push_sequence_snapshot();
                self.sequence.set_speed(speed);
            }
            bx += 36.0 * s;
        }
        let timecode = format!(
            "{:02}:{:05.2} / {:02}:{:05.2}",
            (self.sequence.playhead_s / 60.0).floor() as u32,
            self.sequence.playhead_s % 60.0,
            (duration / 60.0).floor() as u32,
            duration % 60.0
        );
        let tw = ctx.measure(&timecode, 10.5 * s);
        let tc_rect = [
            hx + hw - tw - 16.0 * s,
            hy + (row1_h - 17.0 * s) * 0.5,
            tw + 14.0 * s,
            17.0 * s,
        ];
        ctx.paint_inset(tc_rect, 8.5 * s);
        ctx.draw_text(
            tc_rect[0] + 7.0 * s,
            tc_rect[1] + (tc_rect[3] - 10.5 * s * 1.25) * 0.5,
            10.5 * s,
            [0.72, 0.92, 1.0, 1.0],
            &timecode,
        );

        // Header row 2: edit tools (NLE style).
        let r2y = hy + row1_h + 2.0;
        let r2h = (19.0 * s).max(16.0);
        let gap = 3.0 * s;
        let mut tool_x = hx + 2.0 * s;
        macro_rules! tool {
            ($id:expr, $w:expr, $label:expr) => {{
                let w = $w;
                let clicked = ctx.button($id, [tool_x, r2y, w, r2h], $label, false, 9.4 * s);
                tool_x += w + gap;
                clicked
            }};
        }
        if tool!(0x909, 36.0 * s, if has_font { "撤销" } else { "UNDO" }) {
            self.undo_sequence();
        }
        if tool!(0x90A, 36.0 * s, if has_font { "重做" } else { "REDO" }) {
            self.redo_sequence();
        }
        if tool!(0x90B, 36.0 * s, if has_font { "保存" } else { "SAVE" })
            && let Err(error) = self.save_sequence()
        {
            self.status_extra = format!("时间线保存失败: {error}");
        }
        if tool!(0x90C, 36.0 * s, if has_font { "读取" } else { "LOAD" })
            && let Err(error) = self.load_sequence()
        {
            self.status_extra = format!("时间线读取失败: {error}");
        }
        if tool!(0x906, 40.0 * s, if has_font { "复制" } else { "DUP" })
            && !self.duplicate_selected_clip()
        {
            self.status_extra = "先选中一个剪辑再复制".to_owned();
        }
        if tool!(0x907, 40.0 * s, if has_font { "删除" } else { "DEL" })
            && !self.delete_selected_clip()
        {
            self.status_extra = "先选中一个剪辑再删除".to_owned();
        }
        if tool!(0x908, 52.0 * s, if has_font { "+角色" } else { "+ACTOR" })
            && let Some(id) = self.studio.selected_actor_id()
            && let Some((pos, yaw, scale)) = self.studio.actor_transform(id)
        {
            let before = self.sequence.clone();
            let model = self.studio.actor_model(id);
            let skeleton = model.as_ref().and_then(|stats| {
                if stats.skinned && stats.duration_s > 0.0 {
                    let name = stats
                        .clips
                        .first()
                        .map(|(name, _)| name.clone())
                        .unwrap_or_else(|| "clip0".to_owned());
                    Some((name, stats.duration_s))
                } else {
                    None
                }
            });
            let name = self.studio.actor_name(id).unwrap_or("Actor").to_owned();
            let added = self.sequence.add_actor_track(
                id,
                &name,
                pos,
                yaw,
                scale,
                skeleton.as_ref().map(|(n, d)| (n.as_str(), *d)),
            );
            if added {
                self.push_sequence_before(before);
                self.studio
                    .set_status(format!("已为 {name} 添加动画组轨道"));
            } else {
                self.studio.set_status(format!("{name} 已有动画组轨道"));
            }
        }
        if tool!(0x910, 42.0 * s, if has_font { "分割" } else { "SPLIT" }) {
            self.split_clip_at_playhead();
        }
        if tool!(0x911, 54.0 * s, if has_font { "+关键帧" } else { "+KEY" }) {
            self.add_keyframe_at_playhead();
        }
        if tool!(0x912, 54.0 * s, if has_font { "-关键帧" } else { "-KEY" }) {
            self.delete_selected_keyframes();
        }
        if tool!(0x913, 24.0 * s, "-") {
            let anchor = self.timeline_view_start_s + self.timeline_view_span_s * 0.5;
            self.zoom_timeline(1.35, anchor);
            self.announce_timeline_view();
        }
        if tool!(0x914, 24.0 * s, "+") {
            let anchor = self.timeline_view_start_s + self.timeline_view_span_s * 0.5;
            self.zoom_timeline(1.0 / 1.35, anchor);
            self.announce_timeline_view();
        }
        if tool!(0x915, 34.0 * s, if has_font { "适应" } else { "FIT" }) {
            self.fit_timeline();
            self.status_extra = "时间线视图已适应全部".to_owned();
        }
        if tool!(0x916, 22.0 * s, "<") {
            let delta = -self.timeline_view_span_s * 0.3;
            self.pan_timeline(delta);
            self.announce_timeline_view();
        }
        if tool!(0x917, 22.0 * s, ">") {
            let delta = self.timeline_view_span_s * 0.3;
            self.pan_timeline(delta);
            self.announce_timeline_view();
        }
        let curve_w = 42.0 * s;
        if ctx.button(
            0x930,
            [tool_x, r2y, curve_w, r2h],
            if has_font { "曲线" } else { "CURVE" },
            self.curve_mode,
            9.4 * s,
        ) {
            self.toggle_curve_mode();
        }
        tool_x += curve_w + gap;
        let tool_specs = [
            (
                EditTool::Ripple,
                0x932_u32,
                "波纹",
                "RIPPLE",
                "波纹剪辑: 拖动右边缘并联动后续片段（Shift 全轨联动）",
            ),
            (
                EditTool::Roll,
                0x933_u32,
                "滚动",
                "ROLL",
                "滚动剪辑: 拖动相邻片段的接缝",
            ),
            (
                EditTool::Slip,
                0x934_u32,
                "滑移",
                "SLIP",
                "滑移剪辑: 拖动片段主体改变源内容",
            ),
            (
                EditTool::Slide,
                0x936_u32,
                "滑动",
                "SLIDE",
                "滑动剪辑: 拖动片段并推拉前后相邻片段",
            ),
        ];
        let tool_w = 40.0 * s;
        for (tool, id, label_zh, label_en, hint) in tool_specs {
            let active = self.edit_tool == tool;
            let label = if has_font { label_zh } else { label_en };
            if ctx.button(id, [tool_x, r2y, tool_w, r2h], label, active, 9.4 * s) {
                self.edit_tool = if active { EditTool::Normal } else { tool };
                self.timeline_drag = None;
                self.status_extra = if active {
                    "剪辑工具: 普通".to_owned()
                } else {
                    hint.to_owned()
                };
            }
            tool_x += tool_w + gap;
        }
        if let Some(owner) = self
            .sequence
            .selected_clip
            .and_then(|clip_id| self.sequence.clip_fade_target(clip_id))
            && let Some(curve) = self.sequence.clip_fade_curve(owner)
        {
            let label = if has_font {
                format!("混合 {}", curve.label(true))
            } else {
                format!("MIX {}", curve.label(false))
            };
            let width = (ctx.measure(&label, 9.4 * s) + 14.0 * s).max(52.0 * s);
            if ctx.button(
                0x931,
                [tool_x, r2y, width, r2h],
                &label,
                !curve.is_linear(),
                9.4 * s,
            ) {
                self.push_sequence_snapshot();
                if let Some(next) = self.sequence.cycle_clip_fade_curve(owner) {
                    self.status_extra = format!("交叉混合曲线: {}", next.label(has_font));
                }
            }
            tool_x += width + gap;
        }
        let hint = if has_font {
            if self.curve_mode {
                "曲线模式 · 点选关键帧 · 切换插值并拖手柄"
            } else {
                "滚轮平移 · Ctrl+滚轮缩放 · 点击 / Shift 点击关键帧"
            }
        } else if self.curve_mode {
            "CURVE MODE · CLICK KEY · PICK INTERP · DRAG HANDLES"
        } else {
            "WHEEL PAN · CTRL+WHEEL ZOOM · CLICK / SHIFT CLICK KEY"
        };
        let hw_hint = ctx.measure(hint, 8.5 * s);
        let hint_x = hx + hw - hw_hint - 2.0 * s;
        if hint_x > tool_x + 4.0 * s {
            ctx.draw_text_clipped(
                hint_x,
                r2y + (r2h - 8.5 * s * 1.25) * 0.5,
                8.5 * s,
                EDITOR_DIM,
                hint,
                geom.header,
            );
        }

        // Header row 3: snap toggles, keyframe selection badge, cursor marker.
        let r3y = r2y + r2h + 2.0;
        let r3h = (18.0 * s).max(15.0);
        let chip_h = (16.0 * s).max(13.0);
        let chip_y = r3y + (r3h - chip_h) * 0.5;
        let mut chip_x = hx + 2.0 * s;
        if ctx.button(
            0x920,
            [chip_x, chip_y, 48.0 * s, chip_h],
            if has_font {
                if self.snap_enabled {
                    "吸附 开"
                } else {
                    "吸附 关"
                }
            } else if self.snap_enabled {
                "SNAP ON"
            } else {
                "SNAP OFF"
            },
            self.snap_enabled,
            9.1 * s,
        ) {
            self.snap_enabled = !self.snap_enabled;
            self.status_extra = if self.snap_enabled {
                "吸附: 开"
            } else {
                "吸附: 关"
            }
            .to_owned();
        }
        chip_x += 48.0 * s + gap;
        macro_rules! snap_chip {
            ($id:expr, $w:expr, $label:expr, $flag:ident, $name:expr) => {{
                let w = $w;
                let selected = self.snap_enabled && self.$flag;
                if ctx.button($id, [chip_x, chip_y, w, chip_h], $label, selected, 9.1 * s) {
                    self.$flag = !self.$flag;
                    if self.$flag {
                        self.snap_enabled = true;
                    }
                    self.status_extra =
                        format!("吸附源 {}: {}", $name, if self.$flag { "开" } else { "关" });
                }
                chip_x += w + gap;
            }};
        }
        snap_chip!(
            0x921,
            36.0 * s,
            if has_font { "网格" } else { "GRID" },
            snap_grid,
            "网格"
        );
        snap_chip!(
            0x922,
            44.0 * s,
            if has_font { "关键帧" } else { "KEYS" },
            snap_keyframes,
            "关键帧"
        );
        snap_chip!(
            0x923,
            48.0 * s,
            if has_font { "播放头" } else { "PLAYHEAD" },
            snap_playhead,
            "播放头"
        );
        snap_chip!(
            0x924,
            40.0 * s,
            if has_font { "游标" } else { "CURSOR" },
            snap_cursor,
            "游标"
        );
        let badge = if selected_keys.is_empty() {
            if has_font {
                "未选关键帧".to_owned()
            } else {
                "NO KEY SELECTED".to_owned()
            }
        } else {
            format!("已选 {} 关键帧", selected_keys.len())
        };
        let badge_color = if selected_keys.is_empty() {
            EDITOR_DIM
        } else {
            [1.0, 0.82, 0.28, 1.0]
        };
        let badge_y = r3y + (r3h - 9.0 * s * 1.25) * 0.5;
        ctx.draw_text(chip_x + 4.0 * s, badge_y, 9.0 * s, badge_color, &badge);
        chip_x += ctx.measure(&badge, 9.0 * s) + 10.0 * s;
        const AUDIO_CLIPS: [(&str, f32); 5] = [
            ("sentinel_hum", 1.0),
            ("win", 1.5),
            ("collect", 0.30),
            ("pulse", 0.10),
            ("lose", 1.5),
        ];
        let audio_w = 44.0 * s;
        if ctx.button(
            0x935,
            [chip_x, chip_y, audio_w, chip_h],
            if has_font { "+音频" } else { "+AUDIO" },
            false,
            9.1 * s,
        ) {
            let audio_count: usize = self
                .sequence
                .tracks
                .iter()
                .filter(|track| track.kind == TrackKind::Audio)
                .map(|track| track.clips.len())
                .sum();
            let (name, duration) = AUDIO_CLIPS[audio_count % AUDIO_CLIPS.len()];
            let playhead = self.sequence.playhead_s;
            let before = self.sequence.clone();
            if let Some(clip_id) = self.sequence.add_audio_clip(name, duration, playhead) {
                self.push_sequence_before(before);
                self.selected_keys.clear();
                self.timeline_snap_hint = None;
                let start = self
                    .sequence
                    .find_clip(clip_id)
                    .and_then(|(track, index)| self.sequence.tracks[track].clips.get(index))
                    .map(|clip| clip.start_s)
                    .unwrap_or(playhead);
                self.status_extra = format!("已添加音频剪辑 {name} @ {:.2}s", start);
            } else {
                self.status_extra = "无法添加音频剪辑（轨道数已达上限 8）".to_owned();
            }
        }
        chip_x += audio_w + gap;
        let video_w = 44.0 * s;
        if ctx.button(
            0x937,
            [chip_x, chip_y, video_w, chip_h],
            if has_font { "+视频" } else { "+VIDEO" },
            false,
            9.1 * s,
        ) {
            if self.studio.video_library().is_empty()
                && let Err(error) = self.studio.ensure_demo_video()
            {
                self.status_extra = format!("无法生成演示视频: {error}");
            }
            let summaries = self.studio.video_library().summaries();
            if !summaries.is_empty() {
                let video_count: usize = self
                    .sequence
                    .tracks
                    .iter()
                    .filter(|track| track.kind == TrackKind::Video)
                    .map(|track| track.clips.len())
                    .sum();
                let summary = &summaries[video_count % summaries.len()];
                let _ = self.add_video_summary_to_timeline(summary);
            }
        }
        chip_x += video_w + gap;
        if let Some(marker) = self.cursor_marker_s {
            let label = format!("清除游标 {:.2}s", marker);
            let width = (ctx.measure(&label, 9.1 * s) + 14.0 * s).max(66.0 * s);
            if ctx.button(
                0x925,
                [chip_x, chip_y, width, chip_h],
                &label,
                false,
                9.1 * s,
            ) {
                self.cursor_marker_s = None;
                self.status_extra = "已清除游标标记".to_owned();
            }
            chip_x += width + gap;
        } else {
            let label = if has_font {
                "游标: 未设置"
            } else {
                "CURSOR: NONE"
            };
            ctx.draw_text(
                chip_x,
                r3y + (r3h - 8.6 * s * 1.25) * 0.5,
                8.6 * s,
                EDITOR_DIM,
                label,
            );
            chip_x += ctx.measure(label, 8.6 * s) + gap;
        }
        let row3_hint = if has_font {
            "空白拖动框选 · Shift 加选 · 右键菜单"
        } else {
            "DRAG EMPTY TO BOX-SELECT · SHIFT ADD · RMB MENU"
        };
        let row3_hint_w = ctx.measure(row3_hint, 8.5 * s);
        let row3_hint_x = hx + hw - row3_hint_w - 2.0 * s;
        if row3_hint_x > chip_x + 4.0 * s {
            ctx.draw_text_clipped(
                row3_hint_x,
                r3y + (r3h - 8.5 * s * 1.25) * 0.5,
                8.5 * s,
                EDITOR_DIM,
                row3_hint,
                geom.header,
            );
        }

        // Ruler ticks (following the zoomed/panned view window).
        let [rx, ry, rw, rh] = geom.ruler;
        ctx.ui.rounded_rect_gradient(
            [hx, geom.tracks_y - 1.0, hw, 1.0],
            0.5,
            [1.0, 1.0, 1.0, 0.18],
            [1.0, 1.0, 1.0, 0.03],
        );
        let view_start = geom.view_start_s;
        let view_span = geom.view_span_s.max(1.0e-3);
        let view_end = view_start + view_span;
        let major = ruler_tick_step(view_span);
        let minor = major * 0.5;
        let mut mt = (view_start / minor).ceil() * minor;
        let mut guard = 0usize;
        while mt <= view_end + minor * 1.0e-3 && guard < 512 {
            let step_index = (mt / minor).round() as i64;
            if step_index.rem_euclid(2) != 0 {
                let tx = rx + ((mt - view_start) / view_span).clamp(0.0, 1.0) * rw;
                ctx.ui
                    .rect([tx, ry + rh * 0.62, 1.0, rh * 0.38], [1.0, 1.0, 1.0, 0.10]);
            }
            mt += minor;
            guard += 1;
        }
        let mut t = (view_start / major).ceil() * major;
        guard = 0;
        while t <= view_end + major * 1.0e-3 && guard < 128 {
            let tx = rx + ((t - view_start) / view_span).clamp(0.0, 1.0) * rw;
            ctx.ui
                .rect([tx, ry + rh * 0.35, 1.0, rh * 0.65], [1.0, 1.0, 1.0, 0.30]);
            let t_clamped = t.max(0.0);
            let label = if major >= 1.0 {
                format!("{t_clamped:.0}s")
            } else if major >= 0.25 {
                format!("{t_clamped:.2}s")
            } else {
                format!("{t_clamped:.3}s")
            };
            let lw = ctx.measure(&label, 8.8 * s);
            let lx = if tx + lw + 4.0 * s > rx + rw {
                (tx - lw - 2.0 * s).max(rx)
            } else {
                tx + 3.0 * s
            };
            ctx.draw_text(lx, ry + 1.0 * s, 8.8 * s, EDITOR_DIM, &label);
            t += major;
            guard += 1;
        }

        if self.curve_mode {
            self.paint_curve_editor(ctx, layout, &geom, &selected_keys, has_font);
        } else {
            // Snap grid aligned to the visible ruler minor ticks.
            let grid_step = timeline_grid_step(view_span);
            if grid_step > 1.0e-4 {
                ctx.ui.push_clip(geom.lanes);
                let mut gt = (view_start / grid_step).ceil() * grid_step;
                let mut grid_guard = 0usize;
                while gt <= view_end + grid_step * 1.0e-3 && grid_guard < 600 {
                    let gx = time_to_x(&geom, gt);
                    let step_index = (gt / grid_step).round() as i64;
                    let alpha = if step_index.rem_euclid(2) == 0 {
                        0.085
                    } else {
                        0.045
                    };
                    ctx.ui.rect(
                        [gx, geom.tracks_y, 1.0, geom.lanes[3]],
                        [1.0, 1.0, 1.0, alpha],
                    );
                    gt += grid_step;
                    grid_guard += 1;
                }
                ctx.ui.pop_clip();
            }

            // Track rows and clips.
            let track_colors: [([f32; 4], [f32; 4]); 5] = [
                ([0.022, 0.20, 0.80, 0.66], [0.16, 0.46, 1.0, 0.95]),
                ([0.62, 0.22, 0.02, 0.62], [1.0, 0.60, 0.14, 0.95]),
                ([0.24, 0.10, 0.78, 0.62], [0.62, 0.40, 1.0, 0.95]),
                ([0.015, 0.40, 0.28, 0.66], [0.12, 0.82, 0.60, 0.95]),
                ([0.52, 0.05, 0.26, 0.66], [1.0, 0.26, 0.58, 0.95]),
            ];
            let kind_index = |kind: TrackKind| match kind {
                TrackKind::Skeleton => 0,
                TrackKind::Transform => 1,
                TrackKind::Camera => 2,
                TrackKind::Audio => 3,
                TrackKind::Video => 4,
            };
            let visible = geom.visible_tracks;
            for (row, track) in self.sequence.tracks.iter().take(visible).enumerate() {
                let row_y = geom.tracks_y + row as f32 * geom.track_h;
                let row_h = geom.track_h - 2.0 * s;
                let row_radius = 9.0 * s;
                if row % 2 == 0 {
                    ctx.ui.rounded_rect_gradient(
                        [
                            hx + 1.0 * s,
                            row_y + 1.0 * s,
                            (hw - 2.0 * s).max(1.0),
                            (row_h - 2.0 * s).max(1.0),
                        ],
                        row_radius,
                        [1.0, 1.0, 1.0, 0.055],
                        [1.0, 1.0, 1.0, 0.012],
                    );
                } else {
                    ctx.ui.rounded_rect(
                        [
                            hx + 1.0 * s,
                            row_y + 1.0 * s,
                            (hw - 2.0 * s).max(1.0),
                            (row_h - 2.0 * s).max(1.0),
                        ],
                        row_radius,
                        [0.0, 0.0, 0.0, 0.22],
                    );
                }
                let (fill, stroke) = track_colors[kind_index(track.kind)];
                // Track header.
                let header_rect = [hx, row_y, geom.track_headers[2], row_h];
                ctx.ui.rounded_rect_gradient(
                    [
                        header_rect[0] + 4.0 * s,
                        header_rect[1] + 4.0 * s,
                        3.4 * s,
                        (header_rect[3] - 8.0 * s).max(2.0),
                    ],
                    1.7 * s,
                    stroke,
                    [stroke[0] * 0.7, stroke[1] * 0.7, stroke[2] * 0.8, stroke[3]],
                );
                ctx.ui.push_clip(header_rect);
                let header_text_w = (header_rect[2] - 16.0 * s).max(20.0);
                let header_name =
                    crate::studio_ui::ellipsize(ctx, &track.name, 11.0 * s, header_text_w);
                ctx.draw_text(
                    header_rect[0] + 13.0 * s,
                    row_y + 3.5 * s,
                    (11.0 * s).max(9.5),
                    [0.98, 0.99, 1.0, 1.0],
                    &header_name,
                );
                if geom.track_h >= 28.0 * s {
                    let sub = match track.kind {
                        TrackKind::Skeleton => format!("骨骼 · {} clips", track.clips.len()),
                        TrackKind::Transform => format!("变换关键帧 · {} clips", track.clips.len()),
                        TrackKind::Camera => format!("镜头 · {} clips", track.clips.len()),
                        TrackKind::Audio => format!("音频波形 · {} clips", track.clips.len()),
                        TrackKind::Video => format!("视频 · {} clips", track.clips.len()),
                    };
                    let sub_text =
                        crate::studio_ui::ellipsize(ctx, &sub, (9.2 * s).max(9.0), header_text_w);
                    ctx.draw_text(
                        header_rect[0] + 13.0 * s,
                        row_y + 18.0 * s + if geom.track_h < 40.0 { 0.0 } else { 1.0 * s },
                        (9.2 * s).max(9.0),
                        [0.76, 0.83, 0.95, 1.0],
                        &sub_text,
                    );
                }
                ctx.ui.pop_clip();
                ctx.ui.rounded_rect_gradient(
                    [
                        geom.lane_x,
                        row_y + 2.0 * s,
                        geom.lane_w,
                        (row_h - 4.0 * s).max(2.0),
                    ],
                    row_radius * 0.8,
                    [0.0, 0.0, 0.0, 0.34],
                    [0.0, 0.0, 0.0, 0.18],
                );
                // Clips (clipped to the visible lane window).
                ctx.ui.push_clip(geom.lanes);
                let lane_left = geom.lanes[0];
                let lane_right = geom.lanes[0] + geom.lanes[2];
                for clip in &track.clips {
                    let rect = clip_rect(&geom, row, clip, duration);
                    if rect[0] + rect[2] < lane_left || rect[0] > lane_right {
                        continue;
                    }
                    let selected = self.sequence.selected_clip == Some(clip.id);
                    let selected_indices: Vec<usize> = selected_keys
                        .iter()
                        .filter_map(|&(clip_id, index)| (clip_id == clip.id).then_some(index))
                        .collect();
                    let clip_radius = 8.0 * s;
                    let top = [
                        (fill[0] * 1.10 + 0.012).min(1.0),
                        (fill[1] * 1.10 + 0.012).min(1.0),
                        (fill[2] * 1.10 + 0.012).min(1.0),
                        (fill[3] + 0.06).min(1.0),
                    ];
                    let bottom = [
                        fill[0] * 0.62,
                        fill[1] * 0.62,
                        fill[2] * 0.72,
                        (fill[3] + 0.04).min(1.0),
                    ];
                    if selected {
                        ctx.ui.rounded_shadow(
                            rect,
                            clip_radius,
                            6.0 * s,
                            1.5,
                            [0.24, 0.60, 1.0, 0.38],
                        );
                    }
                    ctx.ui.rounded_rect_gradient(rect, clip_radius, top, bottom);
                    // Glassy top edge inside the clip.
                    ctx.ui.push_clip(rect);
                    ctx.ui.rounded_rect_gradient(
                        [
                            rect[0] + clip_radius * 0.6,
                            rect[1] + 1.2,
                            (rect[2] - clip_radius * 1.2).max(1.0),
                            (rect[3] * 0.40).max(1.0),
                        ],
                        clip_radius * 0.45,
                        [1.0, 1.0, 1.0, 0.20],
                        [1.0, 1.0, 1.0, 0.0],
                    );
                    ctx.ui.pop_clip();
                    if selected {
                        ctx.ui
                            .rounded_outline(rect, clip_radius, 1.7, [1.0, 1.0, 1.0, 0.95]);
                    } else {
                        ctx.ui.rounded_outline_gradient(
                            rect,
                            clip_radius,
                            1.0,
                            [stroke[0], stroke[1], stroke[2], 0.92],
                            [stroke[0] * 0.6, stroke[1] * 0.6, stroke[2] * 0.7, 0.55],
                        );
                    }
                    // Right trim handle (cyan in ripple mode to hint the tool).
                    let ripple_handle = selected && self.edit_tool == EditTool::Ripple;
                    ctx.ui.rounded_rect(
                        [
                            rect[0] + rect[2] - 5.0 * s,
                            rect[1] + 4.0 * s,
                            if ripple_handle { 4.0 * s } else { 3.0 * s },
                            (rect[3] - 8.0 * s).max(2.0),
                        ],
                        if ripple_handle { 2.0 * s } else { 1.5 * s },
                        if ripple_handle {
                            [0.42, 0.86, 1.0, 0.98]
                        } else {
                            [1.0, 1.0, 1.0, if selected { 0.82 } else { 0.34 }]
                        },
                    );
                    ctx.ui.push_clip(rect);
                    // Subtle darkening behind the clip title keeps white
                    // labels legible on every track colour.
                    ctx.ui.push_clip(rect);
                    ctx.ui.rounded_rect_gradient(
                        [
                            rect[0] + 2.0 * s,
                            rect[1] + 1.0 * s,
                            (rect[2] - 4.0 * s).max(1.0),
                            15.0 * s,
                        ],
                        6.0 * s,
                        [0.0, 0.0, 0.0, 0.24],
                        [0.0, 0.0, 0.0, 0.0],
                    );
                    ctx.ui.pop_clip();
                    let clip_title = crate::studio_ui::ellipsize(
                        ctx,
                        &clip.name,
                        (10.5 * s).max(9.5),
                        (rect[2] - 16.0 * s).max(8.0),
                    );
                    ctx.draw_text_clipped(
                        rect[0] + 8.0 * s,
                        rect[1] + 3.5 * s,
                        (10.5 * s).max(9.5),
                        [1.0, 1.0, 1.0, 1.0],
                        &clip_title,
                        rect,
                    );
                    match &clip.kind {
                        ClipKind::Skeleton {
                            source_duration_s,
                            source_in_s,
                            ..
                        } => {
                            // Waveform-like cycle marks so skeletal clips read as
                            // media clips; the slip offset shifts the pattern.
                            let phase = if *source_duration_s > 0.0 {
                                (*source_in_s / *source_duration_s) * std::f32::consts::TAU * 2.0
                            } else {
                                0.0
                            };
                            let bar_y = rect[1] + rect[3] * 0.62;
                            let bar_span = (rect[3] * 0.20).max(4.0 * s);
                            let count = ((rect[2] / (7.0 * s)).floor() as usize).clamp(2, 80);
                            // Very short clips (4+ tracks in compact panels) skip
                            // the decoration so the title stays clean.
                            let show_bars = rect[3] >= 32.0;
                            let count = if show_bars { count } else { 0 };
                            for step in 0..count {
                                let u = (step as f32 + 0.5) / count as f32;
                                let wave = ((u * 22.0 + phase).sin() * 0.5 + 0.5).clamp(0.08, 1.0);
                                let hgt = (bar_span * wave).max(1.5 * s);
                                ctx.ui.rect(
                                    [
                                        rect[0] + 4.0 * s + u * (rect[2] - 8.0 * s),
                                        bar_y - hgt * 0.5,
                                        1.8 * s,
                                        hgt,
                                    ],
                                    [1.0, 1.0, 1.0, 0.48],
                                );
                            }
                            if *source_in_s > 0.01 && rect[2] > 74.0 * s && rect[3] > 34.0 {
                                let badge = format!("源 +{:.2}s", source_in_s);
                                ctx.draw_text_clipped(
                                    rect[0] + 7.0 * s,
                                    rect[1] + rect[3] - 12.5 * s,
                                    8.2 * s,
                                    [0.74, 0.94, 1.0, 0.96],
                                    &badge,
                                    rect,
                                );
                            }
                        }
                        ClipKind::Transform { keys, .. } => {
                            // Mini height curve from keyframe scale/y values.
                            let keys_len = keys.len();
                            if keys_len >= 2 && rect[3] >= 32.0 {
                                let base_y = rect[1] + rect[3] - 5.0 * s;
                                let steps = ((rect[2] / (5.0 * s)) as usize).clamp(4, 96);
                                for step in 0..steps {
                                    let u = step as f32 / steps as f32;
                                    let t = u * clip.duration_s;
                                    let sample = sample_transform_preview(keys, t);
                                    let norm = ((sample.1 - 1300.0) / 900.0).clamp(0.0, 1.0);
                                    let hgt = 2.0 * s + norm * (rect[3] * 0.30);
                                    ctx.ui.rect(
                                        [rect[0] + u * rect[2], base_y - hgt, 1.6 * s, hgt],
                                        [1.0, 1.0, 1.0, 0.36],
                                    );
                                }
                            }
                            draw_keyframes(ctx, rect, clip, selected, &selected_indices, s);
                        }
                        ClipKind::Camera { .. } => {
                            draw_keyframes(ctx, rect, clip, selected, &selected_indices, s);
                        }
                        ClipKind::Audio {
                            clip_name,
                            source_duration_s,
                            source_in_s,
                        } => {
                            let peaks = crate::slice_audio::waveform_peaks(clip_name);
                            let bar_y = rect[1] + rect[3] * 0.60;
                            let bar_span = (rect[3] * 0.26).max(4.0 * s);
                            let count = if rect[3] >= 32.0 {
                                ((rect[2] / (3.0 * s)).floor() as usize).clamp(6, 160)
                            } else {
                                0
                            };
                            let source_duration = (*source_duration_s).max(0.2);
                            for step in 0..count {
                                let u = (step as f32 + 0.5) / count as f32;
                                let amplitude = if let Some(peaks) = &peaks {
                                    let source_pos = ((*source_in_s + u * clip.duration_s)
                                        % source_duration)
                                        / source_duration;
                                    let index = ((source_pos * peaks.len() as f32) as usize)
                                        .min(peaks.len().saturating_sub(1));
                                    peaks.get(index).copied().unwrap_or(0.0)
                                } else {
                                    ((u * 26.0 + *source_in_s * 9.0).sin() * 0.35 + 0.55)
                                        .clamp(0.08, 1.0)
                                };
                                let hgt = (bar_span * amplitude).max(1.6 * s);
                                ctx.ui.rect(
                                    [
                                        rect[0] + 4.0 * s + u * (rect[2] - 8.0 * s),
                                        bar_y - hgt * 0.5,
                                        1.9 * s,
                                        hgt,
                                    ],
                                    [0.72, 1.0, 0.90, 0.82],
                                );
                            }
                            if *source_in_s > 0.01 && rect[2] > 74.0 * s && rect[3] > 34.0 {
                                let badge = format!("源 +{:.2}s", source_in_s);
                                ctx.draw_text_clipped(
                                    rect[0] + 7.0 * s,
                                    rect[1] + rect[3] - 12.5 * s,
                                    8.2 * s,
                                    [0.74, 0.98, 0.92, 0.96],
                                    &badge,
                                    rect,
                                );
                            }
                        }
                        ClipKind::Video {
                            clip_name,
                            source_duration_s,
                            source_in_s,
                        } => {
                            // Filmstrip: cached decoded frame thumbnails along
                            // the lower part of the clip, following source_in.
                            let name_h = (13.0 * s).min(rect[3] * 0.45);
                            let strip = [
                                rect[0] + 3.0 * s,
                                rect[1] + name_h + 1.0 * s,
                                (rect[2] - 6.0 * s).max(1.0),
                                (rect[3] - name_h - 3.0 * s).max(2.0),
                            ];
                            ctx.ui.rounded_rect(strip, 3.0 * s, [0.0, 0.0, 0.0, 0.38]);
                            if let Some(asset) = self.studio.video_library().find(clip_name) {
                                let count =
                                    ((strip[2] / (34.0 * s).max(8.0)).floor() as usize).clamp(1, 8);
                                let tile_w = strip[2] / count as f32;
                                let target_w = (tile_w.round() as u32).clamp(12, 128);
                                let target_h = (strip[3].round() as u32).clamp(8, 72);
                                for tile in 0..count {
                                    let u = (tile as f32 + 0.5) / count as f32;
                                    let frame_idx = asset.timeline_frame_index(
                                        *source_in_s,
                                        u * clip.duration_s,
                                        *source_duration_s,
                                    );
                                    if let Some(thumb) =
                                        asset.thumbnail_fill(frame_idx, target_w, target_h)
                                    {
                                        images.push(UiImage {
                                            rect_px: [
                                                strip[0] + tile as f32 * tile_w,
                                                strip[1],
                                                tile_w,
                                                strip[3],
                                            ],
                                            corner_radius_px: 1.5 * s,
                                            width: thumb.width,
                                            height: thumb.height,
                                            rgba8: thumb.rgba8,
                                        });
                                    }
                                }
                            } else {
                                // Missing library asset: hatched placeholder.
                                let mut hatch = strip[0] + 2.0 * s;
                                while hatch < strip[0] + strip[2] - 2.0 * s {
                                    ctx.ui.rect(
                                        [
                                            hatch,
                                            strip[1] + 2.0 * s,
                                            2.0 * s,
                                            (strip[3] - 4.0 * s).max(1.0),
                                        ],
                                        [1.0, 0.62, 0.82, 0.38],
                                    );
                                    hatch += 7.0 * s;
                                }
                            }
                            if *source_in_s > 0.01 && rect[2] > 74.0 * s && rect[3] > 34.0 {
                                let badge = format!("源 +{:.2}s", source_in_s);
                                ctx.draw_text_clipped(
                                    rect[0] + 7.0 * s,
                                    rect[1] + rect[3] - 12.5 * s,
                                    8.2 * s,
                                    [1.0, 0.86, 0.94, 0.98],
                                    &badge,
                                    rect,
                                );
                            }
                        }
                    }
                    ctx.ui.pop_clip();
                }
                ctx.ui.pop_clip();
                // Crossfade overlap bands between adjacent clips.
                for pair in track.clips.windows(2) {
                    let a = &pair[0];
                    let b = &pair[1];
                    let ov_start = b.start_s;
                    let ov_end = a.end_s().min(b.end_s());
                    if ov_end <= ov_start + 1.0e-3 {
                        continue;
                    }
                    let x0 = time_to_x(&geom, ov_start).max(geom.lanes[0]);
                    let x1 = time_to_x(&geom, ov_end).min(geom.lanes[0] + geom.lanes[2]);
                    if x1 <= x0 {
                        continue;
                    }
                    let rect = [x0, row_y + 2.0 * s, x1 - x0, row_h - 4.0 * s];
                    ctx.ui.push_clip(geom.lanes);
                    ctx.ui.rounded_rect_gradient(
                        rect,
                        7.0 * s,
                        [1.0, 0.86, 0.50, 0.24],
                        [1.0, 0.72, 0.30, 0.14],
                    );
                    ctx.ui
                        .rounded_outline(rect, 7.0 * s, 1.2, [1.0, 0.84, 0.46, 0.85]);
                    ctx.ui.pop_clip();
                }
                if self.edit_tool == EditTool::Roll {
                    for pair in track.clips.windows(2) {
                        let cut = pair[1].start_s;
                        if (pair[0].end_s() - cut).abs() > 0.02 {
                            continue;
                        }
                        let cx = time_to_x(&geom, cut);
                        if cx < geom.lanes[0] || cx > geom.lanes[0] + geom.lanes[2] {
                            continue;
                        }
                        ctx.ui.push_clip(geom.lanes);
                        ctx.ui.rounded_rect(
                            [
                                cx - 1.6 * s,
                                row_y + 4.0 * s,
                                3.2 * s,
                                (row_h - 8.0 * s).max(4.0),
                            ],
                            1.6 * s,
                            [0.42, 0.86, 1.0, 0.95],
                        );
                        ctx.ui
                            .circle([cx, row_y + row_h * 0.5], 5.0 * s, [0.42, 0.86, 1.0, 0.30]);
                        ctx.ui.circle_gradient(
                            [cx, row_y + row_h * 0.5],
                            3.4 * s,
                            [1.0, 1.0, 1.0, 1.0],
                            [0.80, 0.90, 1.0, 1.0],
                        );
                        ctx.ui.pop_clip();
                    }
                }
            }
            if visible == 0 {
                let msg = if has_font {
                    "还没有轨道 · 点「+ 角色轨道」为选中角色生成骨骼/变换轨道"
                } else {
                    "NO TRACKS · PRESS + ACTOR"
                };
                ctx.draw_text_clipped(
                    geom.lane_x + 8.0 * s,
                    geom.tracks_y + 8.0 * s,
                    10.5 * s,
                    EDITOR_DIM,
                    msg,
                    geom.lanes,
                );
            }
        }

        // Playhead (only when inside the zoomed/panned view window).
        let view_span = geom.view_span_s.max(1.0e-3);
        if self.sequence.playhead_s >= geom.view_start_s - 1.0e-3
            && self.sequence.playhead_s <= geom.view_start_s + view_span + 1.0e-3
        {
            let px = geom.lane_x
                + ((self.sequence.playhead_s - geom.view_start_s) / view_span).clamp(0.0, 1.0)
                    * geom.lane_w;
            let ph_top = geom.ruler[1];
            let ph_h = geom.lanes[1] + geom.lanes[3] - ph_top;
            ctx.ui.rounded_rect(
                [px - 4.0 * s, ph_top, 8.0 * s, ph_h],
                4.0 * s,
                [1.0, 0.84, 0.36, 0.16],
            );
            ctx.ui.rounded_rect_gradient(
                [
                    px - 1.2 * s,
                    ph_top + 4.0 * s,
                    2.4 * s,
                    (ph_h - 4.0 * s).max(2.0),
                ],
                1.2 * s,
                [1.0, 0.92, 0.58, 1.0],
                [1.0, 0.76, 0.28, 0.96],
            );
            ctx.ui.rounded_shadow(
                [px - 6.0 * s, ph_top - 0.5 * s, 12.0 * s, 9.0 * s],
                4.5 * s,
                4.0 * s,
                1.5,
                [0.0, 0.0, 0.0, 0.38],
            );
            ctx.ui.rounded_rect_gradient(
                [px - 6.0 * s, ph_top - 0.5 * s, 12.0 * s, 9.0 * s],
                4.5 * s,
                [1.0, 0.94, 0.66, 1.0],
                [1.0, 0.72, 0.24, 1.0],
            );
            ctx.ui.rounded_outline(
                [px - 6.0 * s, ph_top - 0.5 * s, 12.0 * s, 9.0 * s],
                4.5 * s,
                1.0,
                [1.0, 1.0, 1.0, 0.65],
            );
        }

        // Marquee box selection rectangle.
        if input.down
            && let Some(TimelineDrag::BoxSelect { anchor_pointer, .. }) =
                self.timeline_drag.as_ref()
        {
            let anchor = *anchor_pointer;
            let left = anchor[0].min(input.pointer[0]).max(geom.lanes[0]);
            let right = anchor[0]
                .max(input.pointer[0])
                .min(geom.lanes[0] + geom.lanes[2]);
            let top = anchor[1].min(input.pointer[1]).max(geom.lanes[1]);
            let bottom = anchor[1]
                .max(input.pointer[1])
                .min(geom.lanes[1] + geom.lanes[3]);
            if right - left > 1.0 && bottom - top > 1.0 {
                let rect = [left, top, right - left, bottom - top];
                ctx.ui.rounded_rect(rect, 6.0 * s, [0.36, 0.62, 1.0, 0.16]);
                ctx.ui
                    .rounded_outline(rect, 6.0 * s, 1.2, [0.62, 0.86, 1.0, 0.95]);
            }
        }
    }

    fn paint_curve_editor(
        &mut self,
        ctx: &mut PaintCtx<'_>,
        layout: &HostLayout,
        geom: &TimelineGeometry,
        selected_keys: &[(u64, usize)],
        has_font: bool,
    ) {
        let s = layout.scale;
        let (top_bar, graph) = curve_editor_layout(geom, layout);
        let Some(clip) = self.selected_curve_clip() else {
            let msg = if has_font {
                "曲线编辑器 · 先选中一个变换或镜头片段"
            } else {
                "CURVE EDITOR · SELECT A TRANSFORM OR CAMERA CLIP"
            };
            ctx.draw_text_clipped(
                geom.lane_x + 10.0 * s,
                geom.tracks_y + 14.0 * s,
                10.5 * s,
                EDITOR_DIM,
                msg,
                geom.lanes,
            );
            return;
        };
        let channel_count = clip.kind.channel_count().max(1);
        let channel = self.curve_channel.min(channel_count - 1);
        let labels = clip.kind.channel_labels();
        let times = clip.kind.key_times();
        let selected_in_clip: Vec<usize> = selected_keys
            .iter()
            .filter_map(|&(cid, idx)| (cid == clip.id && idx < times.len()).then_some(idx))
            .collect();

        // Channel chips + interpolation mode chips in the graph top strip.
        let gap = 3.0 * s;
        let chip_y = top_bar[1] + 2.0 * s;
        let chip_h = (top_bar[3] - 4.0 * s).max(12.0 * s);
        let mut x = top_bar[0];
        ctx.ui
            .push_clip([top_bar[0], top_bar[1], top_bar[2] * 0.56, top_bar[3]]);
        for (index, label) in labels.iter().enumerate() {
            let w = (ctx.measure(label, 8.6 * s) + 12.0 * s).max(30.0 * s);
            if ctx.button(
                0x940 + index as u32,
                [x, chip_y, w, chip_h],
                label,
                index == channel,
                8.6 * s,
            ) {
                self.curve_channel = index;
            }
            x += w + gap;
        }
        ctx.ui.pop_clip();
        let modes = [
            KeyInterp::Linear,
            KeyInterp::Stepped,
            KeyInterp::Ease,
            KeyInterp::Bezier,
            KeyInterp::AutoClamped,
        ];
        let active_interp = selected_in_clip
            .first()
            .and_then(|&index| self.sequence.key_interp(clip.id, index))
            .unwrap_or(KeyInterp::Linear);
        let mut mode_x = x + 8.0 * s;
        for (index, mode) in modes.iter().enumerate() {
            let label = mode.label(has_font);
            let w = (ctx.measure(label, 8.6 * s) + 12.0 * s).max(32.0 * s);
            if mode_x + w > top_bar[0] + top_bar[2] {
                break;
            }
            if ctx.button(
                0x950 + index as u32,
                [mode_x, chip_y, w, chip_h],
                label,
                !selected_in_clip.is_empty() && active_interp == *mode,
                8.6 * s,
            ) {
                self.apply_curve_interp(clip.id, *mode, &selected_in_clip);
            }
            mode_x += w + gap;
        }
        let template_label = if has_font {
            format!("模板 {}", self.curve_template.label(true))
        } else {
            format!("TPL {}", self.curve_template.label(false))
        };
        let template_w = (ctx.measure(&template_label, 8.6 * s) + 12.0 * s).max(40.0 * s);
        let template_x = mode_x + 4.0 * s;
        let mut controls_end = mode_x;
        if template_x + template_w <= top_bar[0] + top_bar[2] {
            if ctx.button(
                0x955,
                [template_x, chip_y, template_w, chip_h],
                &template_label,
                self.curve_template != CurveTemplate::Linear,
                8.6 * s,
            ) {
                let next = self.curve_template.next();
                let before = self.sequence.clone();
                let count =
                    self.sequence
                        .apply_curve_template(clip.id, channel, &selected_in_clip, next);
                if count > 0 {
                    self.curve_template = next;
                    self.push_sequence_before(before);
                    self.timeline_snap_hint = None;
                    self.status_extra = format!(
                        "曲线模板: {} · 已应用 {} 个关键帧{}",
                        next.label(has_font),
                        count,
                        if selected_in_clip.is_empty() {
                            "（全部）"
                        } else {
                            ""
                        }
                    );
                }
            }
            controls_end = template_x + template_w + gap;
        }
        let readout = format!(
            "{} · {} 键 · 播放头 {:.2}s",
            labels[channel],
            times.len(),
            self.sequence.playhead_s
        );
        let rw = ctx.measure(&readout, 8.4 * s);
        let rx = top_bar[0] + top_bar[2] - rw - 4.0 * s;
        if rx > controls_end + 4.0 * s {
            ctx.draw_text_clipped(
                rx,
                top_bar[1] + (top_bar[3] - 8.4 * s * 1.25) * 0.5,
                8.4 * s,
                EDITOR_DIM,
                &readout,
                top_bar,
            );
        }

        // Left info column (track header area).
        let [hx, hy, _hw, _hh] = geom.track_headers;
        ctx.draw_text_clipped(
            hx + 8.0 * s,
            hy + 6.0 * s,
            10.5 * s,
            EDITOR_TEXT,
            &clip.name,
            geom.track_headers,
        );
        ctx.draw_text_clipped(
            hx + 8.0 * s,
            hy + 22.0 * s,
            9.2 * s,
            EDITOR_ACCENT,
            &format!("曲线 · {}", labels[channel]),
            geom.track_headers,
        );
        ctx.draw_text_clipped(
            hx + 8.0 * s,
            hy + 37.0 * s,
            8.4 * s,
            EDITOR_DIM,
            if has_font {
                "拖点改时间/值 · 贝塞尔拖手柄"
            } else {
                "DRAG POINTS / HANDLES"
            },
            geom.track_headers,
        );
        ctx.draw_text_clipped(
            hx + 8.0 * s,
            hy + 51.0 * s,
            8.4 * s,
            EDITOR_DIM,
            if has_font {
                "钳制无过冲 · 模板套用"
            } else {
                "CLAMPED + TEMPLATES"
            },
            geom.track_headers,
        );

        let [gx, gy, gw, gh] = graph;
        ctx.paint_inset(graph, 12.0 * s);
        let range = curve_value_range(&clip, channel);
        let clip_x0 = time_to_x(geom, clip.start_s).max(gx);
        let clip_x1 = time_to_x(geom, clip.end_s()).min(gx + gw);
        if clip_x1 > clip_x0 {
            ctx.ui.push_clip(graph);
            ctx.ui.rect(
                [clip_x0, gy, clip_x1 - clip_x0, gh],
                [ACCENT[0], ACCENT[1], ACCENT[2], 0.05],
            );
            ctx.ui.pop_clip();
        }
        // Horizontal value grid + labels.
        for row in 0..=4 {
            let t = row as f32 / 4.0;
            let y = gy + gh * t;
            ctx.ui.rect(
                [gx, y, gw, 1.0],
                [
                    1.0,
                    1.0,
                    1.0,
                    if row == 0 || row == 4 { 0.16 } else { 0.07 },
                ],
            );
            let value = range.1 - (range.1 - range.0) * t;
            ctx.draw_text_clipped(
                gx + 4.0 * s,
                y + 2.0 * s,
                8.2 * s,
                EDITOR_DIM,
                &format_curve_value(value),
                graph,
            );
        }
        // Vertical time grid aligned to the visible ruler ticks.
        let grid_step = timeline_grid_step(geom.view_span_s.max(1.0e-3));
        let view_start = geom.view_start_s;
        let view_end = view_start + geom.view_span_s;
        if grid_step > 1.0e-4 {
            ctx.ui.push_clip(graph);
            let mut gt = (view_start / grid_step).ceil() * grid_step;
            let mut guard = 0usize;
            while gt <= view_end + grid_step * 1.0e-3 && guard < 300 {
                let x = time_to_x(geom, gt);
                let index = (gt / grid_step).round() as i64;
                ctx.ui.rect(
                    [x, gy, 1.0, gh],
                    [
                        1.0,
                        1.0,
                        1.0,
                        if index.rem_euclid(2) == 0 { 0.08 } else { 0.04 },
                    ],
                );
                gt += grid_step;
                guard += 1;
            }
            ctx.ui.pop_clip();
        }
        // Curve polyline (two-pixel columns).
        let curve_color = [ACCENT[0], ACCENT[1], ACCENT[2], 0.98];
        ctx.ui.push_clip(graph);
        let x0 = gx.max(time_to_x(geom, clip.start_s));
        let x1 = (gx + gw).min(time_to_x(geom, clip.end_s()));
        if x1 > x0 {
            let step = 2.0_f32.max(1.0 * s);
            let mut px = x0;
            let mut prev_y: Option<f32> = None;
            while px <= x1 + step * 0.5 {
                let sample_x = px.min(x1);
                let t = time_at_x(geom, sample_x, self.sequence.duration_s);
                let local = (t - clip.start_s).clamp(0.0, clip.duration_s);
                let value = self
                    .sequence
                    .sample_clip_channel(clip.id, channel, local)
                    .unwrap_or(range.0);
                let y = curve_value_to_y(graph, range, value).clamp(gy, gy + gh);
                if let Some(py) = prev_y {
                    let xa = (px - step).max(x0);
                    let xb = px.min(x1);
                    if xb > xa {
                        ctx.ui.rect(
                            [
                                xa,
                                py.min(y) - 0.9 * s,
                                (xb - xa).max(1.0),
                                (y - py).abs() + 1.8 * s,
                            ],
                            curve_color,
                        );
                    }
                }
                prev_y = Some(y);
                if px >= x1 {
                    break;
                }
                px += step;
            }
        }
        ctx.ui.pop_clip();
        let curve_clip_rect = [
            gx,
            geom.ruler[1],
            gw,
            geom.lanes[1] + geom.lanes[3] - geom.ruler[1],
        ];
        // Bezier handles for selected keys; auto-clamped keys show derived
        // (non-draggable) flat-free tangents in amber.
        for &index in &selected_in_clip {
            let interp = self.sequence.key_interp(clip.id, index);
            let derived = interp == Some(KeyInterp::AutoClamped);
            if interp != Some(KeyInterp::Bezier) && !derived {
                continue;
            }
            let (Some(&key_t), Some(key_v)) = (
                times.get(index),
                self.sequence.key_channel_value(clip.id, index, channel),
            ) else {
                continue;
            };
            let px0 = time_to_x(geom, clip.start_s + key_t);
            let py0 = curve_value_to_y(graph, range, key_v);
            let (out, inn) = if derived {
                let out = self
                    .sequence
                    .auto_clamped_handle(clip.id, index, channel, true)
                    .map(|(dt, dv)| [key_t + dt, key_v + dv]);
                let inn = self
                    .sequence
                    .auto_clamped_handle(clip.id, index, channel, false)
                    .map(|(dt, dv)| [key_t - dt, key_v + dv]);
                (out, inn)
            } else {
                curve_handle_points(
                    &self.sequence,
                    clip.id,
                    index,
                    channel,
                    key_t,
                    key_v,
                    &times,
                )
            };
            for (is_out, point) in [(true, out), (false, inn)] {
                let Some(point) = point else {
                    continue;
                };
                let hx = time_to_x(geom, clip.start_s + point[0]);
                let hy = curve_value_to_y(graph, range, point[1]);
                ctx.ui.push_clip(curve_clip_rect);
                let line_color = if derived {
                    [1.0, 0.80, 0.36, if is_out { 0.85 } else { 0.65 }]
                } else {
                    [0.50, 0.82, 1.0, if is_out { 0.88 } else { 0.72 }]
                };
                draw_line_segment(ctx, [px0, py0], [hx, hy], 1.2 * s, line_color);
                let knob = if derived { 3.6 * s } else { 4.4 * s };
                ctx.ui.circle(
                    [hx, hy],
                    knob + 1.4 * s,
                    if derived {
                        [1.0, 0.70, 0.20, 0.24]
                    } else {
                        [0.20, 0.54, 1.0, 0.26]
                    },
                );
                ctx.ui.circle(
                    [hx, hy],
                    knob,
                    if derived {
                        [0.44, 0.28, 0.06, 1.0]
                    } else {
                        [0.04, 0.16, 0.36, 1.0]
                    },
                );
                ctx.ui.circle(
                    [hx, hy],
                    knob * 0.52,
                    if derived {
                        [1.0, 0.86, 0.46, 1.0]
                    } else {
                        [0.62, 0.90, 1.0, 1.0]
                    },
                );
                ctx.ui.pop_clip();
            }
        }
        // Keyframe points.
        ctx.ui.push_clip(curve_clip_rect);
        for (index, &key_t) in times.iter().enumerate() {
            let Some(value) = self.sequence.key_channel_value(clip.id, index, channel) else {
                continue;
            };
            let x = time_to_x(geom, clip.start_s + key_t);
            let y = curve_value_to_y(graph, range, value);
            if x < gx - 12.0 * s || x > gx + gw + 12.0 * s {
                continue;
            }
            let selected = selected_in_clip.contains(&index);
            let radius = if selected { 6.4 * s } else { 4.6 * s };
            let color = if selected {
                [1.0, 0.86, 0.36, 1.0]
            } else {
                [1.0, 1.0, 1.0, 0.96]
            };
            if selected {
                ctx.ui
                    .circle([x, y], radius + 4.0 * s, [1.0, 0.82, 0.28, 0.20]);
            }
            diamond(
                ctx,
                [x, y + 0.8 * s],
                radius + 1.2 * s,
                [0.0, 0.0, 0.0, 0.34],
            );
            diamond(ctx, [x, y], radius, color);
            if selected {
                ctx.ui.circle([x, y], radius * 0.36, [1.0, 1.0, 1.0, 0.96]);
            }
        }
        ctx.ui.pop_clip();
    }

    /// Whether the timeline overlay (context menu / cursor marker / snap hint)
    /// needs to be painted above the base HUD layer.
    pub fn timeline_overlay_active(&self) -> bool {
        let has_overlap = !self.curve_mode
            && self.sequence.tracks.iter().any(|track| {
                track
                    .clips
                    .windows(2)
                    .any(|pair| pair[1].start_s < pair[0].end_s() - 1.0e-3)
            });
        self.timeline_menu.is_some()
            || self.cursor_marker_s.is_some()
            || self.timeline_snap_hint.is_some()
            || has_overlap
    }

    /// Paints overlay HUD elements (cursor marker, snap hint, context menu).
    /// Overlay rects render after base HUD glyphs, so opaque pills and menus
    /// cover underlying timeline text cleanly.
    pub fn paint_timeline_overlay(&mut self, ctx: &mut PaintCtx<'_>, layout: &HostLayout) {
        let s = layout.scale;
        let geom = timeline_geometry(
            layout,
            self.sequence.tracks.len(),
            self.timeline_view_start_s,
            self.timeline_view_span_s,
            self.sequence.duration_s,
        );
        let view_span = geom.view_span_s.max(1.0e-3);
        let lanes_span = geom.lanes[1] + geom.lanes[3] - geom.ruler[1];
        let menu_open = self.timeline_menu.is_some();
        if !menu_open {
            if let Some(marker) = self.cursor_marker_s
                && marker >= geom.view_start_s - 1.0e-3
                && marker <= geom.view_start_s + view_span + 1.0e-3
            {
                let mx = time_to_x(&geom, marker);
                ctx.ui
                    .push_clip([geom.lane_x, geom.ruler[1], geom.lane_w, lanes_span]);
                ctx.ui.rect(
                    [mx - 0.75 * s, geom.ruler[1], 1.5 * s, lanes_span],
                    [0.25, 0.86, 0.98, 0.72],
                );
                let label = format!("游标 {:.2}s", marker);
                let lw = ctx.measure(&label, 8.2 * s);
                let lx = if mx + lw + 10.0 * s > geom.lane_x + geom.lane_w {
                    mx - lw - 6.0 * s
                } else {
                    mx + 4.0 * s
                };
                let badge = [lx, geom.ruler[1] + 1.0 * s, lw + 8.0 * s, 14.0 * s];
                ctx.paint_inset(badge, 7.0 * s);
                ctx.ui
                    .rounded_outline(badge, 7.0 * s, 1.0, [0.25, 0.86, 0.98, 0.80]);
                ctx.draw_text(
                    lx + 3.0 * s,
                    geom.ruler[1] + 2.0 * s,
                    8.2 * s,
                    [0.72, 0.96, 1.0, 1.0],
                    &label,
                );
                ctx.ui.pop_clip();
            }
            if let Some(hint) = self.timeline_snap_hint.clone()
                && hint.time_s >= geom.view_start_s - 1.0e-3
                && hint.time_s <= geom.view_start_s + view_span + 1.0e-3
            {
                let sx = time_to_x(&geom, hint.time_s);
                ctx.ui
                    .push_clip([geom.lane_x, geom.ruler[1], geom.lane_w, lanes_span]);
                ctx.ui.rect(
                    [sx - 1.0 * s, geom.ruler[1], 2.0 * s, lanes_span],
                    [0.55, 1.0, 0.72, 0.95],
                );
                let lw = ctx.measure(&hint.label, 8.6 * s);
                let lx = if sx + lw + 12.0 * s > geom.lane_x + geom.lane_w {
                    (sx - lw - 10.0 * s).max(geom.lane_x)
                } else {
                    sx + 4.0 * s
                };
                let ly = geom.tracks_y + 2.0 * s;
                let pill = [lx, ly, lw + 12.0 * s, 16.0 * s];
                ctx.ui.rounded_rect_gradient(
                    pill,
                    8.0 * s,
                    [0.05, 0.22, 0.16, 0.92],
                    [0.02, 0.12, 0.09, 0.92],
                );
                ctx.ui
                    .rounded_outline(pill, 8.0 * s, 1.0, [0.55, 1.0, 0.72, 0.85]);
                ctx.draw_text(
                    lx + 5.0 * s,
                    ly + 2.0 * s,
                    8.6 * s,
                    [0.80, 1.0, 0.86, 1.0],
                    &hint.label,
                );
                ctx.ui.pop_clip();
            }
        }
        if !menu_open && !self.curve_mode {
            for (row, track) in self
                .sequence
                .tracks
                .iter()
                .take(geom.visible_tracks)
                .enumerate()
            {
                for pair in track.clips.windows(2) {
                    let a = &pair[0];
                    let b = &pair[1];
                    let ov_start = b.start_s;
                    let ov_end = a.end_s().min(b.end_s());
                    if ov_end <= ov_start + 1.0e-3 {
                        continue;
                    }
                    let x0 = time_to_x(&geom, ov_start).max(geom.lanes[0]);
                    let x1 = time_to_x(&geom, ov_end).min(geom.lanes[0] + geom.lanes[2]);
                    if x1 <= x0 {
                        continue;
                    }
                    let row_y = geom.tracks_y + row as f32 * geom.track_h;
                    let rect = [x0, row_y + 2.0 * s, x1 - x0, geom.track_h - 4.0 * s];
                    let active =
                        self.sequence.playhead_s >= ov_start && self.sequence.playhead_s < ov_end;
                    let curve_label = b.fade_curve.label(ctx.has_font);
                    let blend_prefix = match (track.kind, ctx.has_font) {
                        (TrackKind::Skeleton, true) => "姿态混合",
                        (TrackKind::Skeleton, false) => "POSE MIX",
                        (_, true) => "交叉混合",
                        (_, false) => "CROSS",
                    };
                    let (full_label, short_label) = if active {
                        let active_poses = if track.kind == TrackKind::Skeleton {
                            track
                                .clips
                                .iter()
                                .filter(|clip| {
                                    self.sequence.playhead_s >= clip.start_s
                                        && self.sequence.playhead_s < clip.end_s()
                                })
                                .count()
                        } else {
                            0
                        };
                        if active_poses >= 3 {
                            (
                                format!("{blend_prefix}·{curve_label} {active_poses} 段姿态"),
                                format!("{active_poses} 段"),
                            )
                        } else {
                            let wa = self.sequence.clip_blend_weight(a.id).unwrap_or(1.0);
                            let wb = self.sequence.clip_blend_weight(b.id).unwrap_or(1.0);
                            (
                                format!(
                                    "{blend_prefix}·{curve_label} A {:.0}% ⇄ B {:.0}%",
                                    wa * 100.0,
                                    wb * 100.0
                                ),
                                format!("{:.0}% ⇄ {:.0}%", wa * 100.0, wb * 100.0),
                            )
                        }
                    } else {
                        (
                            format!("{blend_prefix}·{curve_label} {:.1}s", ov_end - ov_start),
                            format!("{:.1}s", ov_end - ov_start),
                        )
                    };
                    let mut label_scale = 8.6 * s;
                    let mut label = full_label;
                    let mut lw = ctx.measure(&label, label_scale);
                    if lw + 10.0 * s > rect[2] {
                        label = short_label;
                        lw = ctx.measure(&label, label_scale);
                    }
                    if lw + 10.0 * s > rect[2] {
                        label_scale = 7.2 * s;
                        lw = ctx.measure(&label, label_scale);
                    }
                    if lw + 10.0 * s <= rect[2] {
                        let lx = rect[0] + (rect[2] - lw) * 0.5;
                        let ly = rect[1] + rect[3] - 17.0 * s;
                        let pill = [lx - 4.0 * s, ly - 1.0 * s, lw + 8.0 * s, 14.0 * s];
                        ctx.ui.rect(pill, [0.045, 0.032, 0.010, 1.0]);
                        ctx.ui.outline(pill, [1.0, 0.82, 0.42, 0.88]);
                        ctx.draw_text(
                            lx,
                            ly + 1.0 * s + (8.6 - label_scale / s).max(0.0) * s * 0.5,
                            label_scale,
                            [1.0, 0.90, 0.62, 1.0],
                            &label,
                        );
                    }
                }
            }
        }
        let Some(target) = self.timeline_menu.clone() else {
            return;
        };
        let entries = self.timeline_menu_entries(&target);
        let (rect, rects) = timeline_menu_layout(layout, target.anchor, &entries);
        let menu_radius = 13.0 * s;
        ctx.ui
            .rounded_shadow(rect, menu_radius, 12.0 * s, 4.0 * s, [0.0, 0.0, 0.0, 0.55]);
        ctx.ui.rounded_rect_gradient(
            rect,
            menu_radius,
            [0.060, 0.085, 0.155, 0.98],
            [0.030, 0.040, 0.085, 0.98],
        );
        ctx.ui.rounded_outline_gradient(
            rect,
            menu_radius,
            1.2,
            [1.0, 1.0, 1.0, 0.52],
            [0.62, 0.78, 1.0, 0.22],
        );
        let item_radius = 8.0 * s;
        for (entry, item_rect) in entries.iter().zip(rects.iter()) {
            if entry.action.is_none() {
                ctx.ui.rounded_rect_gradient(
                    [
                        item_rect[0] + 6.0 * s,
                        item_rect[1] + item_rect[3] * 0.5,
                        (item_rect[2] - 12.0 * s).max(1.0),
                        1.0,
                    ],
                    0.5,
                    [1.0, 1.0, 1.0, 0.16],
                    [1.0, 1.0, 1.0, 0.04],
                );
                continue;
            }
            let hovered = entry.enabled && rect_contains(*item_rect, ctx.pointer);
            if hovered {
                let item = [
                    item_rect[0] + 3.0 * s,
                    item_rect[1] + 1.0 * s,
                    (item_rect[2] - 6.0 * s).max(1.0),
                    (item_rect[3] - 2.0 * s).max(1.0),
                ];
                ctx.ui.rounded_rect_gradient(
                    item,
                    item_radius,
                    [0.34, 0.64, 1.0, 0.42],
                    [0.16, 0.38, 0.92, 0.28],
                );
                ctx.ui.rounded_outline_gradient(
                    item,
                    item_radius,
                    1.0,
                    [0.76, 0.93, 1.0, 0.60],
                    [0.30, 0.58, 1.0, 0.25],
                );
            }
            let color = if !entry.enabled {
                [0.38, 0.42, 0.50, 1.0]
            } else if hovered {
                [1.0, 1.0, 1.0, 1.0]
            } else {
                [0.93, 0.95, 1.0, 1.0]
            };
            ctx.draw_text_clipped(
                item_rect[0] + 10.0 * s,
                item_rect[1] + (item_rect[3] - 10.0 * s * 1.25) * 0.5,
                10.0 * s,
                color,
                &entry.label,
                *item_rect,
            );
        }
    }
}

fn sample_transform_preview(keys: &[TransformKey], t: f32) -> (f32, f32) {
    if keys.is_empty() {
        return (0.0, 1600.0);
    }
    if t <= keys[0].time_s {
        return (keys[0].yaw_deg, keys[0].position_mm[1]);
    }
    for pair in keys.windows(2) {
        if t <= pair[1].time_s {
            let span = (pair[1].time_s - pair[0].time_s).max(1.0e-6);
            let u = ((t - pair[0].time_s) / span).clamp(0.0, 1.0);
            return (
                pair[0].yaw_deg + (pair[1].yaw_deg - pair[0].yaw_deg) * u,
                pair[0].position_mm[1] + (pair[1].position_mm[1] - pair[0].position_mm[1]) * u,
            );
        }
    }
    let last = keys.last().unwrap();
    (last.yaw_deg, last.position_mm[1])
}

fn ruler_tick_step(span: f32) -> f32 {
    let raw = (span / 8.0).max(0.02);
    const STEPS: [f32; 12] = [
        0.02, 0.05, 0.1, 0.2, 0.25, 0.5, 1.0, 2.0, 5.0, 10.0, 20.0, 50.0,
    ];
    for step in STEPS {
        if raw <= step {
            return step;
        }
    }
    100.0
}

fn diamond(ctx: &mut PaintCtx<'_>, center: [f32; 2], radius: f32, color: [f32; 4]) {
    let [cx, cy] = center;
    let top = [cx, cy - radius];
    let right = [cx + radius, cy];
    let bottom = [cx, cy + radius];
    let left = [cx - radius, cy];
    ctx.ui.triangle(top, right, bottom, color);
    ctx.ui.triangle(top, bottom, left, color);
}

fn draw_keyframes(
    ctx: &mut PaintCtx<'_>,
    rect: [f32; 4],
    clip: &SequenceClip,
    selected: bool,
    selected_indices: &[usize],
    s: f32,
) {
    let keys = clip.kind.key_times();
    if keys.is_empty() {
        return;
    }
    for (index, key_time) in keys.iter().enumerate() {
        let u = (key_time / clip.duration_s.max(0.01)).clamp(0.0, 1.0);
        let kx = rect[0] + u * rect[2];
        let ky = rect[1] + rect[3] * 0.62;
        let is_selected = selected_indices.contains(&index);
        let half = if is_selected { 5.6 * s } else { 4.0 * s };
        let color = if is_selected {
            [1.0, 0.86, 0.36, 1.0]
        } else if selected {
            [1.0, 1.0, 1.0, 1.0]
        } else {
            [1.0, 0.97, 0.88, 0.96]
        };
        if is_selected {
            ctx.ui
                .circle([kx, ky], half + 4.0 * s, [1.0, 0.82, 0.28, 0.20]);
        }
        // Dark seat under the diamond keeps it readable on bright clips.
        diamond(
            ctx,
            [kx, ky + 0.8 * s],
            half + 1.2 * s,
            [0.0, 0.0, 0.0, 0.34],
        );
        diamond(ctx, [kx, ky], half, color);
        if is_selected {
            ctx.ui.circle([kx, ky], half * 0.34, [1.0, 1.0, 1.0, 0.96]);
        }
    }
}

/// Host-side tests (layout, timeline geometry, sequence integration, events).
#[cfg(test)]
mod tests {
    use super::*;
    use crate::animation_sequence::FadeCurve;
    use crate::editor_protocol::{ViewportActor, ViewportCamera};
    use lssmj_ui::UiCanvas;

    #[test]
    fn host_layout_fits_common_editor_windows() {
        for (w, h) in [
            (720.0, 520.0),
            (1024.0, 768.0),
            (1280.0, 800.0),
            (1600.0, 900.0),
        ] {
            let layout = host_layout(w, h);
            for rect in [
                layout.top_bar,
                layout.assets,
                layout.inspector,
                layout.viewport_frame,
                layout.timeline,
            ] {
                assert!(rect[0] >= 0.0 && rect[1] >= 0.0);
                assert!(rect[0] + rect[2] <= w + 0.01, "right overflow {rect:?}");
                assert!(rect[1] + rect[3] <= h + 0.01, "bottom overflow {rect:?}");
                assert!(rect[2] > 0.0 && rect[3] > 0.0);
            }
            assert!(layout.assets[0] + layout.assets[2] < layout.viewport_frame[0]);
            assert!(layout.viewport_frame[0] + layout.viewport_frame[2] < layout.inspector[0]);
            assert!(layout.top_bar[1] + layout.top_bar[3] < layout.viewport_frame[1]);
            assert!(layout.viewport_frame[1] + layout.viewport_frame[3] < layout.timeline[1]);
            let content = layout.viewport_content;
            assert!(content[0] >= layout.viewport_frame[0]);
            assert!(content[1] >= layout.viewport_frame[1]);
            assert!(
                content[0] + content[2]
                    <= layout.viewport_frame[0] + layout.viewport_frame[2] + 0.01
            );
            assert!(
                content[1] + content[3]
                    <= layout.viewport_frame[1] + layout.viewport_frame[3] + 0.01
            );
        }
    }

    #[test]
    fn timeline_geometry_maps_time_to_lanes_and_tracks() {
        let layout = host_layout(1280.0, 800.0);
        let geom = timeline_geometry(&layout, 3, 0.0, 8.0, 8.0);
        assert_eq!(geom.visible_tracks, 3);
        assert!(geom.lane_w > 300.0);
        assert!(geom.track_h >= 20.0 * geom.scale);
        assert!((geom.header[3] - 68.0 * geom.scale).abs() < 0.01);
        let t = time_at_x(&geom, geom.lane_x + geom.lane_w * 0.5, 8.0);
        assert!((t - 4.0).abs() < 1e-3);
        let t0 = time_at_x(&geom, geom.lane_x - 50.0, 8.0);
        let t1 = time_at_x(&geom, geom.lane_x + geom.lane_w + 50.0, 8.0);
        assert_eq!((t0, t1), (0.0, 8.0));
    }

    #[test]
    fn host_wires_sequence_to_studio_and_viewport_events() {
        let mut host = EditorHostState::new(None);
        assert!(host.sequence.tracks.len() >= 2);
        // Scrub to a transform keyframe and apply -> studio actor transform
        // matches the sampled sequence value.
        host.sequence.seek(1.7);
        assert!(host.sequence.take_dirty());
        host.apply_sequence();
        let hero = host.studio.selected_actor_id().unwrap();
        let (pos, yaw, scale) = host.studio.actor_transform(hero).unwrap();
        assert!((pos[1] - 1880.0).abs() < 1e-3);
        assert!((yaw - 6.0).abs() < 1e-3);
        assert!((scale - 1.5 * 1.12).abs() < 1e-3);
        // Camera clip at 2.4 s applied to studio orbit camera.
        host.sequence.seek(2.4);
        host.apply_sequence();
        let camera = host.studio.camera_viewport();
        assert!((camera.yaw_deg - 34.0).abs() < 1e-3);
        assert!((camera.pitch_deg + 12.0).abs() < 1e-3);

        // Viewport events update studio state.
        host.handle_viewport_event(ViewportEvent::Ready {
            hwnd: 0x1234,
            pid: 77,
        });
        assert_eq!(host.viewport_pid(), Some(77));
        assert_eq!(host.viewport_hwnd(), Some(0x1234));
        host.handle_viewport_event(ViewportEvent::ActorMoved {
            id: hero,
            position_mm: [300.0, 1700.0, -6600.0],
        });
        let (pos, _, _) = host.studio.actor_transform(hero).unwrap();
        assert_eq!(pos, [300.0, 1700.0, -6600.0]);
        host.handle_viewport_event(ViewportEvent::CameraChanged {
            camera: ViewportCamera {
                yaw_deg: 45.0,
                pitch_deg: -10.0,
                distance_mm: 5100.0,
                ..ViewportCamera::default()
            },
        });
        assert!((host.studio.camera_viewport().yaw_deg - 45.0).abs() < 1e-3);
        host.handle_viewport_event(ViewportEvent::SelectActor { id: None });
        assert_eq!(host.studio.selected_actor_id(), None);
        host.handle_viewport_event(ViewportEvent::Key {
            code: "KeyR".to_owned(),
        });
        assert_eq!(host.studio.camera_viewport(), ViewportCamera::default());
    }

    fn paint_host_input(host: &mut EditorHostState, layout: &HostLayout, input: StudioInput) {
        let mut hud = UiCanvas::new(1280, 800);
        let mut images = Vec::new();
        let mut ctx = PaintCtx {
            ui: &mut hud,
            font: None,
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
        host.paint(&mut ctx, layout, &input, &mut images);
    }

    fn click_host(host: &mut EditorHostState, layout: &HostLayout, point: [f32; 2]) {
        paint_host_input(
            host,
            layout,
            StudioInput {
                pointer: point,
                pressed: true,
                down: true,
                ..StudioInput::default()
            },
        );
        paint_host_input(
            host,
            layout,
            StudioInput {
                pointer: point,
                released: true,
                ..StudioInput::default()
            },
        );
    }

    fn paint_host_images(
        host: &mut EditorHostState,
        layout: &HostLayout,
        input: StudioInput,
    ) -> Vec<UiImage> {
        let mut hud = UiCanvas::new(1280, 800);
        let mut images = Vec::new();
        let mut ctx = PaintCtx {
            ui: &mut hud,
            font: None,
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
        host.paint(&mut ctx, layout, &input, &mut images);
        images
    }

    fn fallback_width(text: &str, px: f32) -> f32 {
        let mut hud = UiCanvas::new(64, 32);
        let mut ctx = PaintCtx {
            ui: &mut hud,
            font: None,
            has_font: false,
            pointer: [0.0, 0.0],
            pressed: false,
            down: false,
            released: false,
            wheel: 0.0,
            active: None,
            claimed: false,
            shaped: std::collections::HashMap::new(),
        };
        ctx.measure(text, px)
    }

    fn paint_host(
        host: &mut EditorHostState,
        layout: &HostLayout,
        pointer: [f32; 2],
        pressed: bool,
        down: bool,
        released: bool,
    ) {
        paint_host_input(
            host,
            layout,
            StudioInput {
                pointer,
                pressed,
                down,
                released,
                ..StudioInput::default()
            },
        );
    }

    #[test]
    fn timeline_pointer_drags_clip_and_trims_timeline() {
        let layout = host_layout(1280.0, 800.0);
        let mut host = EditorHostState::new(None);
        let duration = host.sequence.duration_s;
        let geom = timeline_geometry(
            &layout,
            host.sequence.tracks.len(),
            host.timeline_view_start_s,
            host.timeline_view_span_s,
            duration,
        );
        let row = host
            .sequence
            .tracks
            .iter()
            .position(|track| track.kind == TrackKind::Transform)
            .expect("transform track");
        let clip = host.sequence.tracks[row].clips[0].clone();
        let rect = clip_rect(&geom, row, &clip, duration);
        let press = [rect[0] + rect[2] * 0.3, rect[1] + rect[3] * 0.5];
        // Body drag moves the clip.
        paint_host(&mut host, &layout, press, true, true, false);
        paint_host(
            &mut host,
            &layout,
            [press[0] + 120.0, press[1]],
            false,
            true,
            false,
        );
        paint_host(
            &mut host,
            &layout,
            [press[0] + 120.0, press[1]],
            false,
            false,
            true,
        );
        let moved = host.sequence.tracks[row].clips[0].clone();
        assert!(moved.start_s > 1.0, "clip moved: start={}", moved.start_s);
        // Trim the right edge.
        let rect = clip_rect(&geom, row, &moved, duration);
        let trim_press = [rect[0] + rect[2] - 4.0, rect[1] + rect[3] * 0.5];
        paint_host(&mut host, &layout, trim_press, true, true, false);
        paint_host(
            &mut host,
            &layout,
            [trim_press[0] - 140.0, trim_press[1]],
            false,
            true,
            false,
        );
        paint_host(
            &mut host,
            &layout,
            [trim_press[0] - 140.0, trim_press[1]],
            false,
            false,
            true,
        );
        let trimmed = host.sequence.tracks[row].clips[0].clone();
        assert!(
            trimmed.duration_s < moved.duration_s - 0.5,
            "trimmed: {}",
            trimmed.duration_s
        );
        // Scrub the ruler.
        let ruler = geom.ruler;
        let scrub_x = ruler[0] + ruler[2] * 0.5;
        paint_host(
            &mut host,
            &layout,
            [scrub_x, ruler[1] + 8.0],
            true,
            true,
            false,
        );
        paint_host(
            &mut host,
            &layout,
            [scrub_x, ruler[1] + 8.0],
            false,
            false,
            true,
        );
        assert!(
            (host.sequence.playhead_s - 4.0).abs() < 0.1,
            "playhead={}",
            host.sequence.playhead_s
        );
    }

    #[test]
    fn host_timeline_undo_redo_and_save_load_round_trip() {
        let layout = host_layout(1280.0, 800.0);
        let mut host = EditorHostState::new(None);
        let temp = std::env::temp_dir().join(format!(
            "trit-host-sequence-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos())
        ));
        let path = temp.join("animations/studio_sequence.motion.json");
        host.animation_path = Some(path.clone());
        let duration = host.sequence.duration_s;
        let row = host
            .sequence
            .tracks
            .iter()
            .position(|track| track.kind == TrackKind::Transform)
            .expect("transform track");
        let geom = timeline_geometry(
            &layout,
            host.sequence.tracks.len(),
            host.timeline_view_start_s,
            host.timeline_view_span_s,
            duration,
        );
        let original_clip = host.sequence.tracks[row].clips[0].clone();
        let original_start = original_clip.start_s;
        let rect = clip_rect(&geom, row, &original_clip, duration);
        let press = [rect[0] + rect[2] * 0.3, rect[1] + rect[3] * 0.5];
        paint_host(&mut host, &layout, press, true, true, false);
        paint_host(
            &mut host,
            &layout,
            [press[0] + 120.0, press[1]],
            false,
            true,
            false,
        );
        paint_host(
            &mut host,
            &layout,
            [press[0] + 120.0, press[1]],
            false,
            false,
            true,
        );
        let moved_start = host.sequence.tracks[row].clips[0].start_s;
        assert!(moved_start > original_start + 0.5, "moved: {moved_start}");
        assert!(host.can_undo_sequence());
        assert!(host.undo_sequence());
        assert_eq!(host.sequence.tracks[row].clips[0].start_s, original_start);
        assert!(host.can_redo_sequence());
        assert!(host.redo_sequence());
        assert_eq!(host.sequence.tracks[row].clips[0].start_s, moved_start);

        // Save / load round-trip.
        let saved = host.save_sequence().unwrap();
        assert_eq!(saved, path);
        let json = std::fs::read_to_string(&path).unwrap();
        assert!(json.contains("trit-animation 1"));
        assert!(json.contains("transform"));
        let clip_id = host.sequence.tracks[row].clips[0].id;
        host.sequence.move_clip(clip_id, 0.0);
        assert_eq!(host.sequence.tracks[row].clips[0].start_s, 0.0);
        host.load_sequence().unwrap();
        let (loaded_row, loaded_clip) = host.sequence.find_clip(clip_id).unwrap();
        assert_eq!(loaded_row, row);
        assert_eq!(
            host.sequence.tracks[row].clips[loaded_clip].start_s,
            moved_start
        );
        assert_eq!(host.sequence.tracks.len(), 2);

        // Invalid file is rejected and keeps the current timeline.
        std::fs::write(&path, "{\"schema\":\"bad\"}").unwrap();
        let before = host.sequence.tracks[row].clips[loaded_clip].start_s;
        assert!(host.load_sequence().is_err());
        assert_eq!(host.sequence.tracks[row].clips[loaded_clip].start_s, before);
        let _ = std::fs::remove_dir_all(&temp);
    }

    #[test]
    fn timeline_zoom_pan_split_and_keyframe_editing() {
        let layout = host_layout(1280.0, 800.0);
        let mut host = EditorHostState::new(None);
        let duration = host.sequence.duration_s;
        let geom0 = timeline_geometry(
            &layout,
            host.sequence.tracks.len(),
            host.timeline_view_start_s,
            host.timeline_view_span_s,
            duration,
        );
        assert!((geom0.header[3] - 68.0 * geom0.scale).abs() < 0.01);
        // Ctrl+wheel zooms around the pointer time; plain wheel pans.
        let ruler_y = geom0.ruler[1] + 8.0;
        let lane_mid_x = geom0.lane_x + geom0.lane_w * 0.5;
        paint_host_input(
            &mut host,
            &layout,
            StudioInput {
                pointer: [lane_mid_x, ruler_y],
                wheel: 20.0,
                ctrl_down: true,
                ..StudioInput::default()
            },
        );
        assert!(
            host.timeline_view_span_s < duration - 0.5,
            "zoomed span={}",
            host.timeline_view_span_s
        );
        let anchor = host.timeline_view_start_s + host.timeline_view_span_s * 0.5;
        assert!(
            (anchor - duration * 0.5).abs() < 0.2,
            "zoom anchor={anchor}"
        );
        let before_pan = host.timeline_view_start_s;
        paint_host_input(
            &mut host,
            &layout,
            StudioInput {
                pointer: [lane_mid_x, ruler_y],
                wheel: -20.0,
                ..StudioInput::default()
            },
        );
        assert!(
            (host.timeline_view_start_s - before_pan).abs() > 0.05,
            "wheel pan: {} -> {}",
            before_pan,
            host.timeline_view_start_s
        );
        host.fit_timeline();
        assert_eq!(host.timeline_view_start_s, 0.0);
        assert!((host.timeline_view_span_s - duration).abs() < 1e-3);
        host.zoom_timeline(0.5, 4.0);
        let geom = timeline_geometry(
            &layout,
            host.sequence.tracks.len(),
            host.timeline_view_start_s,
            host.timeline_view_span_s,
            duration,
        );
        let mapped = time_at_x(&geom, geom.lane_x + geom.lane_w * 0.5, duration);
        assert!((mapped - 4.0).abs() < 0.05, "zoom anchor mapping: {mapped}");
        host.fit_timeline();

        // Split the transform clip at 2.4 s through the host edit API.
        let row = host
            .sequence
            .tracks
            .iter()
            .position(|track| track.kind == TrackKind::Transform)
            .expect("transform track");
        let transform_id = host.sequence.tracks[row].clips[0].id;
        host.sequence.select_clip(Some(transform_id));
        host.sequence.seek(2.4);
        host.apply_sequence();
        assert!(host.split_clip_at_playhead());
        assert_eq!(host.sequence.tracks[row].clips.len(), 2);
        let right_id = host.sequence.selected_clip.unwrap();
        assert_ne!(right_id, transform_id);
        let right_clip = host.sequence.selected_clip().unwrap().clone();
        assert_eq!(right_clip.kind.key_count(), 4);

        // Add a keyframe at 3.5 s from the current posed transform.
        host.sequence.seek(3.5);
        host.apply_sequence();
        assert!(host.add_keyframe_at_playhead());
        let after_add = host.sequence.selected_clip().unwrap().clone();
        assert_eq!(after_add.kind.key_count(), 5);

        // Click the second keyframe on the lane, then delete it.
        let geom = timeline_geometry(
            &layout,
            host.sequence.tracks.len(),
            host.timeline_view_start_s,
            host.timeline_view_span_s,
            duration,
        );
        let rect = clip_rect(&geom, row, &after_add, duration);
        let key_time = after_add.kind.key_times()[1];
        let press = [
            rect[0] + (key_time / after_add.duration_s.max(0.01)) * rect[2],
            rect[1] + rect[3] * 0.62,
        ];
        paint_host(&mut host, &layout, press, true, true, false);
        assert_eq!(host.selected_keys, vec![(right_id, 1)]);
        paint_host(&mut host, &layout, press, false, false, true);
        assert!(host.delete_selected_keyframes());
        assert_eq!(host.sequence.selected_clip().unwrap().kind.key_count(), 4);
        // Undo delete -> 5 keys, undo add -> 4 keys, undo split -> 1 clip.
        assert!(host.undo_sequence());
        let (_, clip_index) = host.sequence.find_clip(right_id).unwrap();
        assert_eq!(
            host.sequence.tracks[row].clips[clip_index].kind.key_count(),
            5
        );
        assert!(host.undo_sequence());
        let (_, clip_index) = host.sequence.find_clip(right_id).unwrap();
        assert_eq!(
            host.sequence.tracks[row].clips[clip_index].kind.key_count(),
            4
        );
        assert!(host.undo_sequence());
        assert_eq!(host.sequence.tracks[row].clips.len(), 1);

        // Zoom/pan clamp keeps the view valid at extremes.
        host.pan_timeline(-100.0);
        assert_eq!(host.timeline_view_start_s, 0.0);
        host.zoom_timeline(0.001, 0.0);
        assert!(host.timeline_view_span_s >= 0.25);
    }

    fn full_geom(host: &EditorHostState, layout: &HostLayout) -> TimelineGeometry {
        timeline_geometry(
            layout,
            host.sequence.tracks.len(),
            host.timeline_view_start_s,
            host.timeline_view_span_s,
            host.sequence.duration_s,
        )
    }

    fn paint_overlay(host: &mut EditorHostState, layout: &HostLayout, pointer: [f32; 2]) -> bool {
        let mut overlay = UiCanvas::new(1280, 800);
        let mut ctx = PaintCtx {
            ui: &mut overlay,
            font: None,
            has_font: false,
            pointer,
            pressed: false,
            down: false,
            released: false,
            wheel: 0.0,
            active: None,
            claimed: false,
            shaped: std::collections::HashMap::new(),
        };
        host.paint_timeline_overlay(&mut ctx, layout);
        !overlay.is_empty()
    }

    fn key_counts(host: &EditorHostState, clip_id: u64) -> usize {
        let (track, clip) = host.sequence.find_clip(clip_id).expect("clip");
        host.sequence.tracks[track].clips[clip].kind.key_count()
    }

    fn key_times_of(host: &EditorHostState, clip_id: u64) -> Vec<f32> {
        let (track, clip) = host.sequence.find_clip(clip_id).expect("clip");
        host.sequence.tracks[track].clips[clip].kind.key_times()
    }

    #[test]
    fn timeline_marquee_multi_select_moves_and_deletes_keyframes() {
        let layout = host_layout(1280.0, 800.0);
        let mut host = EditorHostState::new(None);
        let geom = full_geom(&host, &layout);
        let row = host
            .sequence
            .tracks
            .iter()
            .position(|track| track.kind == TrackKind::Transform)
            .expect("transform track");
        let cam_row = host
            .sequence
            .tracks
            .iter()
            .position(|track| track.kind == TrackKind::Camera)
            .expect("camera track");
        let t_clip = host.sequence.tracks[row].clips[0].clone();
        let c_clip = host.sequence.tracks[cam_row].clips[0].clone();
        let t_times = t_clip.kind.key_times();
        let c_times = c_clip.kind.key_times();
        let t1 = key_screen_pos(&geom, row, &t_clip, t_times[1]);
        let t2 = key_screen_pos(&geom, row, &t_clip, t_times[2]);
        let t3 = key_screen_pos(&geom, row, &t_clip, t_times[3]);
        let c1 = key_screen_pos(&geom, cam_row, &c_clip, c_times[1]);

        // Shift+drag marquee starting on the clip body: selects transform keys
        // 1 & 2 and camera key 1 (3 keys), without moving the playhead.
        let start = [t1[0] - 20.0, t1[1]];
        let end = [t2[0] + 12.0, c1[1] + 4.0];
        paint_host_input(
            &mut host,
            &layout,
            StudioInput {
                pointer: start,
                pressed: true,
                down: true,
                shift_down: true,
                ..StudioInput::default()
            },
        );
        assert!(matches!(
            host.timeline_drag,
            Some(TimelineDrag::BoxSelect { additive: true, .. })
        ));
        paint_host_input(
            &mut host,
            &layout,
            StudioInput {
                pointer: end,
                down: true,
                shift_down: true,
                ..StudioInput::default()
            },
        );
        paint_host_input(
            &mut host,
            &layout,
            StudioInput {
                pointer: end,
                released: true,
                shift_down: true,
                ..StudioInput::default()
            },
        );
        assert_eq!(
            host.selected_keys,
            vec![(t_clip.id, 1), (t_clip.id, 2), (c_clip.id, 1)]
        );
        assert!(host.status_extra.contains("框选"), "{}", host.status_extra);
        assert_eq!(host.sequence.playhead_s, 0.0);

        // Shift+click toggles an additional key in and out.
        paint_host_input(
            &mut host,
            &layout,
            StudioInput {
                pointer: t3,
                pressed: true,
                down: true,
                shift_down: true,
                ..StudioInput::default()
            },
        );
        paint_host_input(
            &mut host,
            &layout,
            StudioInput {
                pointer: t3,
                released: true,
                shift_down: true,
                ..StudioInput::default()
            },
        );
        assert_eq!(host.selected_keys.len(), 4);
        assert!(host.selected_keys.contains(&(t_clip.id, 3)));
        paint_host_input(
            &mut host,
            &layout,
            StudioInput {
                pointer: t3,
                pressed: true,
                down: true,
                shift_down: true,
                ..StudioInput::default()
            },
        );
        paint_host_input(
            &mut host,
            &layout,
            StudioInput {
                pointer: t3,
                released: true,
                shift_down: true,
                ..StudioInput::default()
            },
        );
        assert_eq!(host.selected_keys.len(), 3);

        // Plain click on a selected key keeps the multi-selection and dragging
        // it moves all three keys by the same delta (snapped to the playhead).
        host.sequence.seek(2.4);
        let delta_s = 0.7;
        let dx = (delta_s / host.sequence.duration_s) * geom.lane_w;
        paint_host_input(
            &mut host,
            &layout,
            StudioInput {
                pointer: t1,
                pressed: true,
                down: true,
                ..StudioInput::default()
            },
        );
        assert!(matches!(
            host.timeline_drag,
            Some(TimelineDrag::Keyframes { .. })
        ));
        let moved_to = [t1[0] + dx, t1[1]];
        paint_host_input(
            &mut host,
            &layout,
            StudioInput {
                pointer: moved_to,
                down: true,
                ..StudioInput::default()
            },
        );
        let hint = host.timeline_snap_hint.clone().expect("playhead snap hint");
        assert!(hint.label.contains("播放头"), "hint={}", hint.label);
        assert!(
            (hint.time_s - 2.4).abs() < 1.0e-2,
            "hint time={}",
            hint.time_s
        );
        assert!(host.status_extra.contains("吸附"), "{}", host.status_extra);
        paint_host_input(
            &mut host,
            &layout,
            StudioInput {
                pointer: moved_to,
                released: true,
                ..StudioInput::default()
            },
        );
        assert!(host.timeline_drag.is_none());
        let moved_t = key_times_of(&host, t_clip.id);
        assert!((moved_t[1] - 2.0).abs() < 2.0e-2, "{moved_t:?}");
        assert!((moved_t[2] - 3.3).abs() < 2.0e-2, "{moved_t:?}");
        assert!((moved_t[3] - 3.9).abs() < 1.0e-3, "{moved_t:?}");
        assert!((key_times_of(&host, c_clip.id)[1] - 3.1).abs() < 2.0e-2);
        // The whole drag produced exactly one undo step.
        assert_eq!(host.undo_stack.len(), 1);

        // Batch delete removes all selected keys (3) and is undoable.
        assert!(host.delete_selected_keyframes());
        assert_eq!(key_counts(&host, t_clip.id), 3);
        assert_eq!(key_counts(&host, c_clip.id), 4);
        assert!(host.selected_keys.is_empty());
        assert!(
            host.status_extra.contains("已删除 3 个关键帧"),
            "{}",
            host.status_extra
        );
        assert!(host.undo_sequence());
        assert_eq!(key_counts(&host, t_clip.id), 5);
        assert_eq!(key_counts(&host, c_clip.id), 5);
        let restored_t = key_times_of(&host, t_clip.id);
        assert!((restored_t[1] - 2.0).abs() < 2.0e-2, "{restored_t:?}");
        assert!(host.undo_sequence());
        let original_t = key_times_of(&host, t_clip.id);
        assert!((original_t[1] - 1.3).abs() < 1.0e-3, "{original_t:?}");
        assert!((original_t[2] - 2.6).abs() < 1.0e-3, "{original_t:?}");
        assert!((key_times_of(&host, c_clip.id)[1] - 2.4).abs() < 1.0e-3);

        // Plain marquee from an empty lane gap + click-without-drag scrubs.
        paint_host_input(
            &mut host,
            &layout,
            StudioInput {
                pointer: start,
                pressed: true,
                down: true,
                shift_down: true,
                ..StudioInput::default()
            },
        );
        paint_host_input(
            &mut host,
            &layout,
            StudioInput {
                pointer: end,
                down: true,
                shift_down: true,
                ..StudioInput::default()
            },
        );
        paint_host_input(
            &mut host,
            &layout,
            StudioInput {
                pointer: end,
                released: true,
                shift_down: true,
                ..StudioInput::default()
            },
        );
        // Clear, then a plain drag from empty lane row 0 before the clip:
        host.selected_keys.clear();
        let empty = [
            geom.lane_x + 0.1 * geom.lane_w / host.sequence.duration_s,
            geom.tracks_y + geom.track_h * 0.5,
        ];
        let far = [t2[0] + 5.0, c1[1] + 4.0];
        paint_host_input(
            &mut host,
            &layout,
            StudioInput {
                pointer: empty,
                pressed: true,
                down: true,
                ..StudioInput::default()
            },
        );
        paint_host_input(
            &mut host,
            &layout,
            StudioInput {
                pointer: far,
                down: true,
                ..StudioInput::default()
            },
        );
        paint_host_input(
            &mut host,
            &layout,
            StudioInput {
                pointer: far,
                released: true,
                ..StudioInput::default()
            },
        );
        assert!(
            host.selected_keys.len() >= 4,
            "marquee selected={:?}",
            host.selected_keys
        );
        assert_eq!(host.sequence.playhead_s, 2.4);
        // Plain click on empty lane (before the transform clip) seeks the playhead.
        let click = [
            geom.lane_x + (0.2 / host.sequence.duration_s) * geom.lane_w,
            geom.tracks_y + geom.track_h * 0.5,
        ];
        paint_host_input(
            &mut host,
            &layout,
            StudioInput {
                pointer: click,
                pressed: true,
                down: true,
                ..StudioInput::default()
            },
        );
        paint_host_input(
            &mut host,
            &layout,
            StudioInput {
                pointer: click,
                released: true,
                ..StudioInput::default()
            },
        );
        assert!(
            (host.sequence.playhead_s - 0.2).abs() < 0.05,
            "playhead={}",
            host.sequence.playhead_s
        );
    }

    #[test]
    fn timeline_snap_targets_grid_keyframes_playhead_and_cursor() {
        let layout = host_layout(1280.0, 800.0);
        let mut host = EditorHostState::new(None);
        let geom = full_geom(&host, &layout);
        let threshold = snap_threshold_s(&geom);
        host.sequence.seek(3.5);
        host.cursor_marker_s = Some(3.33);
        let row = host
            .sequence
            .tracks
            .iter()
            .position(|track| track.kind == TrackKind::Transform)
            .expect("transform track");
        let clip_id = host.sequence.tracks[row].clips[0].id;

        // Grid: minor tick step is 0.5 s in the full 8 s view.
        let (time_s, kind) = host.snap_time(2.02, threshold, &geom, &[]);
        assert!((time_s - 2.0).abs() < 1.0e-3, "grid time={time_s}");
        assert_eq!(kind, Some(SnapKind::Grid));

        // Keyframe at 3.0 s (transform key 2) wins over grid 3.0.
        let (time_s, kind) = host.snap_time(3.03, threshold, &geom, &[(clip_id, 0)]);
        assert!((time_s - 3.0).abs() < 1.0e-3, "key time={time_s}");
        assert_eq!(kind, Some(SnapKind::Keyframe));
        // Selected (excluded) key no longer snaps.
        let (time_s, kind) = host.snap_time(3.03, threshold, &geom, &[(clip_id, 2)]);
        assert!((time_s - 3.0).abs() < 1.0e-3);
        assert_eq!(kind, Some(SnapKind::Grid));

        // Playhead at 3.5 s wins over grid 3.5.
        let (time_s, kind) = host.snap_time(3.52, threshold, &geom, &[]);
        assert!((time_s - 3.5).abs() < 1.0e-3);
        assert_eq!(kind, Some(SnapKind::Playhead));
        host.snap_playhead = false;
        let (_, kind) = host.snap_time(3.52, threshold, &geom, &[]);
        assert_eq!(kind, Some(SnapKind::Grid));

        // Cursor marker at 3.33 s.
        let (time_s, kind) = host.snap_time(3.34, threshold, &geom, &[]);
        assert!((time_s - 3.33).abs() < 1.0e-3, "marker time={time_s}");
        assert_eq!(kind, Some(SnapKind::Marker));
        host.snap_grid = false;
        let (_, kind) = host.snap_time(3.52, threshold, &geom, &[]);
        assert_eq!(kind, None, "grid & playhead disabled should not snap");
        // Nothing in range with all sources disabled.
        host.snap_keyframes = false;
        host.snap_cursor = false;
        let (time_s, kind) = host.snap_time(3.34, threshold, &geom, &[]);
        assert!((time_s - 3.34).abs() < 1.0e-6);
        assert_eq!(kind, None);
        // Master switch off disables everything.
        host.snap_enabled = false;
        host.snap_grid = true;
        host.snap_playhead = true;
        let (_, kind) = host.snap_time(3.52, threshold, &geom, &[]);
        assert_eq!(kind, None);
    }

    #[test]
    fn timeline_context_menu_deletes_keys_and_sets_cursor_marker() {
        let layout = host_layout(1280.0, 800.0);
        let mut host = EditorHostState::new(None);
        let geom = full_geom(&host, &layout);
        let row = host
            .sequence
            .tracks
            .iter()
            .position(|track| track.kind == TrackKind::Transform)
            .expect("transform track");
        let clip = host.sequence.tracks[row].clips[0].clone();
        let key_pos = key_screen_pos(&geom, row, &clip, clip.kind.key_times()[2]);

        // Right click on an unselected keyframe selects it and opens the menu.
        paint_host_input(
            &mut host,
            &layout,
            StudioInput {
                pointer: key_pos,
                right_pressed: true,
                right_down: true,
                ..StudioInput::default()
            },
        );
        let target = host.timeline_menu.clone().expect("context menu");
        assert_eq!(host.selected_keys, vec![(clip.id, 2)]);
        assert!(host.timeline_overlay_active());
        assert!(paint_overlay(&mut host, &layout, key_pos));
        assert!(
            (target.time_s - 3.0).abs() < 1.0e-2,
            "target={}",
            target.time_s
        );
        let entries = host.timeline_menu_entries(&target);
        let (_, rects) = timeline_menu_layout(&layout, target.anchor, &entries);
        assert_eq!(entries.len(), rects.len());
        let delete_index = entries
            .iter()
            .position(|entry| entry.action == Some(TimelineMenuAction::DeleteKeys))
            .expect("delete item");
        assert!(entries[delete_index].enabled);
        assert!(entries[delete_index].label.contains('1'));
        // Release of the right button keeps the menu open.
        paint_host_input(
            &mut host,
            &layout,
            StudioInput {
                pointer: key_pos,
                right_released: true,
                ..StudioInput::default()
            },
        );
        assert!(host.timeline_menu.is_some());

        // Clicking the delete item executes the batch delete and closes the menu.
        let item = rects[delete_index];
        let center = [item[0] + item[2] * 0.5, item[1] + item[3] * 0.5];
        paint_host_input(
            &mut host,
            &layout,
            StudioInput {
                pointer: center,
                pressed: true,
                down: true,
                ..StudioInput::default()
            },
        );
        assert!(host.timeline_menu.is_none());
        assert_eq!(key_counts(&host, clip.id), 4);
        assert!(host.selected_keys.is_empty());
        assert!(!host.timeline_overlay_active());
        assert!(
            host.status_extra.contains("已删除 1 个关键帧"),
            "{}",
            host.status_extra
        );
        paint_host_input(
            &mut host,
            &layout,
            StudioInput {
                pointer: center,
                released: true,
                ..StudioInput::default()
            },
        );
        assert!(host.undo_sequence());
        assert_eq!(key_counts(&host, clip.id), 5);

        // Right click on the ruler -> set cursor marker from the menu.
        let marker_time = 3.33_f32;
        let ruler_point = [time_to_x(&geom, marker_time), geom.ruler[1] + 8.0];
        paint_host_input(
            &mut host,
            &layout,
            StudioInput {
                pointer: ruler_point,
                right_pressed: true,
                right_down: true,
                ..StudioInput::default()
            },
        );
        let target = host.timeline_menu.clone().expect("ruler menu");
        assert!((target.time_s - marker_time).abs() < 0.05);
        let entries = host.timeline_menu_entries(&target);
        let (_, rects) = timeline_menu_layout(&layout, target.anchor, &entries);
        let index = entries
            .iter()
            .position(|entry| entry.action == Some(TimelineMenuAction::SetCursorMarker))
            .expect("marker item");
        let item = rects[index];
        let center = [item[0] + item[2] * 0.5, item[1] + item[3] * 0.5];
        paint_host_input(
            &mut host,
            &layout,
            StudioInput {
                pointer: center,
                pressed: true,
                down: true,
                ..StudioInput::default()
            },
        );
        assert!(host.timeline_menu.is_none());
        let marker = host.cursor_marker_s.expect("marker set");
        assert!((marker - marker_time).abs() < 0.05, "marker={marker}");
        assert!(
            host.status_extra.contains("游标标记"),
            "{}",
            host.status_extra
        );
        assert!(host.timeline_overlay_active());
        assert!(paint_overlay(&mut host, &layout, ruler_point));
        // Menu layout stays inside the timeline panel.
        let (menu_rect, _) = timeline_menu_layout(&layout, ruler_point, &entries);
        assert!(menu_rect[1] >= layout.timeline[1] - 0.01);
        assert!(
            menu_rect[1] + menu_rect[3] <= layout.timeline[1] + layout.timeline[3] + 0.01,
            "menu overflows timeline: {menu_rect:?} vs {:?}",
            layout.timeline
        );

        // Right click again: clear cursor marker via menu.
        paint_host_input(
            &mut host,
            &layout,
            StudioInput {
                pointer: ruler_point,
                right_pressed: true,
                right_down: true,
                ..StudioInput::default()
            },
        );
        let target = host.timeline_menu.clone().expect("ruler menu 2");
        let entries = host.timeline_menu_entries(&target);
        let (_, rects) = timeline_menu_layout(&layout, target.anchor, &entries);
        let index = entries
            .iter()
            .position(|entry| entry.action == Some(TimelineMenuAction::ClearCursorMarker))
            .expect("clear marker item");
        assert!(entries[index].enabled);
        let item = rects[index];
        let center = [item[0] + item[2] * 0.5, item[1] + item[3] * 0.5];
        paint_host_input(
            &mut host,
            &layout,
            StudioInput {
                pointer: center,
                pressed: true,
                down: true,
                ..StudioInput::default()
            },
        );
        assert!(host.cursor_marker_s.is_none());
        assert!(
            host.status_extra.contains("已清除游标"),
            "{}",
            host.status_extra
        );
        paint_host_input(
            &mut host,
            &layout,
            StudioInput {
                pointer: center,
                released: true,
                ..StudioInput::default()
            },
        );

        // Select-all via context menu on an empty lane, then clicking outside
        // an open menu only closes it.
        let empty_point = [time_to_x(&geom, 0.15), geom.tracks_y + geom.track_h * 0.5];
        paint_host_input(
            &mut host,
            &layout,
            StudioInput {
                pointer: empty_point,
                right_pressed: true,
                right_down: true,
                ..StudioInput::default()
            },
        );
        let target = host.timeline_menu.clone().expect("empty lane menu");
        let entries = host.timeline_menu_entries(&target);
        let (_, rects) = timeline_menu_layout(&layout, target.anchor, &entries);
        let index = entries
            .iter()
            .position(|entry| entry.action == Some(TimelineMenuAction::SelectAllKeys))
            .expect("select all item");
        let item = rects[index];
        let center = [item[0] + item[2] * 0.5, item[1] + item[3] * 0.5];
        paint_host_input(
            &mut host,
            &layout,
            StudioInput {
                pointer: center,
                pressed: true,
                down: true,
                ..StudioInput::default()
            },
        );
        assert_eq!(host.selected_keys.len(), 10);
        assert!(
            host.status_extra.contains("已全选 10 个关键帧"),
            "{}",
            host.status_extra
        );
        paint_host_input(
            &mut host,
            &layout,
            StudioInput {
                pointer: center,
                released: true,
                ..StudioInput::default()
            },
        );
        // Re-open a menu then right click again to dismiss it.
        paint_host_input(
            &mut host,
            &layout,
            StudioInput {
                pointer: empty_point,
                right_pressed: true,
                right_down: true,
                ..StudioInput::default()
            },
        );
        assert!(host.timeline_menu.is_some());
        paint_host_input(
            &mut host,
            &layout,
            StudioInput {
                pointer: empty_point,
                right_pressed: true,
                right_down: true,
                ..StudioInput::default()
            },
        );
        assert!(host.timeline_menu.is_none());
        // Left click far outside the menu closes it without acting on lanes.
        paint_host_input(
            &mut host,
            &layout,
            StudioInput {
                pointer: empty_point,
                right_pressed: true,
                right_down: true,
                ..StudioInput::default()
            },
        );
        assert!(host.timeline_menu.is_some());
        let header_point = [geom.header[0] + 2.0, geom.header[1] + 4.0];
        paint_host_input(
            &mut host,
            &layout,
            StudioInput {
                pointer: header_point,
                pressed: true,
                down: true,
                ..StudioInput::default()
            },
        );
        assert!(host.timeline_menu.is_none());
        assert_eq!(host.selected_keys.len(), 10);
    }

    #[test]
    fn host_paints_chrome_and_timeline_without_viewport_process() {
        let mut host = EditorHostState::new(None);
        let layout = host_layout(1280.0, 800.0);
        let mut hud = UiCanvas::new(1280, 800);
        let mut images = Vec::new();
        let mut ctx = PaintCtx {
            ui: &mut hud,
            font: None,
            has_font: false,
            pointer: [-1.0, -1.0],
            pressed: false,
            down: false,
            released: false,
            wheel: 0.0,
            active: None,
            claimed: false,
            shaped: std::collections::HashMap::new(),
        };
        host.paint(&mut ctx, &layout, &StudioInput::default(), &mut images);
        assert!(!hud.vertices().is_empty());
        let sync_actors: Vec<ViewportActor> = host.studio.viewport_actors(0.0);
        assert!(!sync_actors.is_empty());
        assert!(host.viewport_hwnd().is_none());
    }

    #[test]
    fn curve_editor_drags_points_changes_modes_and_handles() {
        let layout = host_layout(1280.0, 800.0);
        let mut host = EditorHostState::new(None);
        let geom = full_geom(&host, &layout);
        host.toggle_curve_mode();
        assert!(host.curve_mode);
        let clip = host.selected_curve_clip().expect("curve clip selected");
        assert!(matches!(clip.kind, ClipKind::Transform { .. }));
        host.curve_channel = 1; // Y channel
        let (_, graph) = curve_editor_layout(&geom, &layout);
        let range = curve_value_range(&clip, 1);
        let key_t = clip.kind.key_times()[1];
        let key_v = clip.kind.key_channel_value(1, 1).unwrap();
        let px = time_to_x(&geom, clip.start_s + key_t);
        let py = curve_value_to_y(graph, range, key_v);
        paint_host_input(
            &mut host,
            &layout,
            StudioInput {
                pointer: [px, py],
                pressed: true,
                down: true,
                ..StudioInput::default()
            },
        );
        assert!(matches!(
            host.timeline_drag,
            Some(TimelineDrag::CurvePoint {
                key_index: 1,
                channel: 1,
                ..
            })
        ));
        assert_eq!(host.selected_keys, vec![(clip.id, 1)]);
        // Drag the point down (lower value) and slightly right.
        let drag_to = [px + 12.0, py + 24.0];
        paint_host_input(
            &mut host,
            &layout,
            StudioInput {
                pointer: drag_to,
                down: true,
                ..StudioInput::default()
            },
        );
        let moved_v = host.sequence.key_channel_value(clip.id, 1, 1).unwrap();
        assert!(moved_v < key_v - 10.0, "moved_v={moved_v}");
        let moved_t = host.sequence.key_local_time(clip.id, 1).unwrap();
        assert!(moved_t > key_t + 0.02, "moved_t={moved_t}");
        assert!(host.status_extra.contains("曲线"), "{}", host.status_extra);
        paint_host_input(
            &mut host,
            &layout,
            StudioInput {
                pointer: drag_to,
                released: true,
                ..StudioInput::default()
            },
        );
        assert!(host.timeline_drag.is_none());
        assert_eq!(host.undo_stack.len(), 1);
        assert!(host.undo_sequence());
        assert!((host.sequence.key_channel_value(clip.id, 1, 1).unwrap() - key_v).abs() < 1e-3);

        // Set Bezier on the key and drag its outgoing handle.
        host.selected_keys = vec![(clip.id, 1)];
        host.apply_curve_interp(clip.id, KeyInterp::Bezier, &[1]);
        assert_eq!(
            host.sequence.key_interp(clip.id, 1),
            Some(KeyInterp::Bezier)
        );
        assert!(
            host.status_extra.contains("贝塞尔"),
            "{}",
            host.status_extra
        );
        let clip = host.clip_snapshot(clip.id).unwrap();
        let times = clip.kind.key_times();
        let (out, _) = curve_handle_points(&host.sequence, clip.id, 1, 1, times[1], key_v, &times);
        let out = out.expect("out handle");
        let hx = time_to_x(&geom, clip.start_s + out[0]);
        let hy = curve_value_to_y(graph, range, out[1]);
        paint_host_input(
            &mut host,
            &layout,
            StudioInput {
                pointer: [hx, hy],
                pressed: true,
                down: true,
                ..StudioInput::default()
            },
        );
        assert!(matches!(
            host.timeline_drag,
            Some(TimelineDrag::CurveHandle {
                key_index: 1,
                is_out: true,
                ..
            })
        ));
        paint_host_input(
            &mut host,
            &layout,
            StudioInput {
                pointer: [hx + 14.0, hy - 22.0],
                down: true,
                ..StudioInput::default()
            },
        );
        let handle = host.sequence.key_handle(clip.id, 1, 1).unwrap();
        assert!(handle[2] > 0.2, "handle={handle:?}");
        assert!(handle[3] > 5.0, "handle={handle:?}");
        paint_host_input(
            &mut host,
            &layout,
            StudioInput {
                pointer: [hx + 14.0, hy - 22.0],
                released: true,
                ..StudioInput::default()
            },
        );
        assert!(
            host.status_extra.contains("曲线手柄"),
            "{}",
            host.status_extra
        );
        // Painting the curve editor and its overlay produces vertices.
        paint_host(&mut host, &layout, [px, py], false, false, false);
        assert!(host.timeline_overlay_active() || host.curve_mode);
        // Toggling back restores the track view state.
        host.toggle_curve_mode();
        assert!(!host.curve_mode);
        assert!(host.timeline_drag.is_none());
    }

    #[test]
    fn layouts_fit_narrow_short_and_large_windows() {
        for (w, h) in [
            (720.0_f32, 480.0_f32),
            (720.0, 520.0),
            (900.0, 760.0),
            (1024.0, 700.0),
            (1280.0, 800.0),
            (1440.0, 900.0),
            (1600.0, 600.0),
            (1920.0, 1080.0),
        ] {
            let layout = host_layout(w, h);
            for rect in [
                layout.top_bar,
                layout.assets,
                layout.inspector,
                layout.viewport_frame,
                layout.timeline,
            ] {
                assert!(rect[0] >= 0.0 && rect[1] >= 0.0, "{w}x{h}: {rect:?}");
                assert!(rect[0] + rect[2] <= w + 0.01, "{w}x{h}: {rect:?}");
                assert!(rect[1] + rect[3] <= h + 0.01, "{w}x{h}: {rect:?}");
                assert!(rect[2] > 0.0 && rect[3] > 0.0);
            }
            assert!(layout.assets[0] + layout.assets[2] < layout.inspector[0]);
            assert!(layout.top_bar[1] + layout.top_bar[3] < layout.viewport_frame[1]);
            assert!(layout.viewport_frame[1] + layout.viewport_frame[3] < layout.timeline[1]);
            assert!(
                layout.viewport_content[2] >= 160.0,
                "{w}x{h} viewport too narrow"
            );
            assert!(
                layout.viewport_content[3] >= 100.0,
                "{w}x{h} viewport too short"
            );
            let geom = timeline_geometry(&layout, 3, 0.0, 8.0, 8.0);
            assert!(geom.visible_tracks >= 3, "{w}x{h} tracks hidden");
            assert!(geom.lane_w >= 220.0, "{w}x{h} lane_w={}", geom.lane_w);
            let (top_bar, graph) = curve_editor_layout(&geom, &layout);
            assert!(top_bar[3] >= 12.0, "{w}x{h} curve chips too short");
            assert!(graph[3] >= 20.0, "{w}x{h} curve graph too short");
            // Header tool row must stay inside the header on every supported width.
            // Row-2 tools end at 816s; the widest fallback fade chip
            // ("MIX LINEAR") adds 104s of content.
            let tools_w = (816.0 + 104.0) * layout.scale;
            assert!(
                tools_w <= geom.header[2] + 0.01,
                "{w}x{h} timeline toolbar overflows: {tools_w} > {}",
                geom.header[2]
            );
        }
    }

    #[test]
    fn edit_tools_ripple_roll_slip_and_fade_chip_drive_the_sequence() {
        let layout = host_layout(1280.0, 800.0);
        let mut host = EditorHostState::new(None);
        let s = layout.scale;
        // The headless host has no model stats, so add a 2.0 s skeleton clip
        // for the hero and duplicate it into an abutting 3-clip track.
        assert!(host.sequence.add_actor_track(
            1,
            "Hero",
            [0.0, 1600.0, -6800.0],
            -18.0,
            1.5,
            Some(("SentinelSway", 2.0)),
        ));
        let sk_track = host
            .sequence
            .tracks
            .iter()
            .position(|track| track.kind == TrackKind::Skeleton)
            .expect("skeleton track");
        let clip0 = host.sequence.tracks[sk_track].clips[0].id;
        host.sequence.select_clip(Some(clip0));
        assert!(host.sequence.duplicate_selected_clip());
        let clip1 = host.sequence.selected_clip.expect("first duplicate");
        assert!(host.sequence.duplicate_selected_clip());
        let _clip2 = host.sequence.selected_clip.expect("second duplicate");
        let starts: Vec<f32> = host.sequence.tracks[sk_track]
            .clips
            .iter()
            .map(|clip| clip.start_s)
            .collect();
        assert_eq!(starts, vec![0.0, 2.0, 4.0]);
        let geom = full_geom(&host, &layout);
        let row_y = geom.tracks_y + geom.track_h * 0.5;

        // Ripple tool: drag clip0's right edge from 2.0 s to 1.0 s; later clips
        // on the track follow by -1.0 s.
        host.edit_tool = EditTool::Ripple;
        let edge = time_to_x(&geom, 2.0) - 2.0 * s;
        let to_time = time_to_x(&geom, 1.0);
        paint_host_input(
            &mut host,
            &layout,
            StudioInput {
                pointer: [edge, row_y],
                pressed: true,
                down: true,
                ..StudioInput::default()
            },
        );
        assert!(matches!(
            host.timeline_drag,
            Some(TimelineDrag::ClipRipple { clip_id, .. }) if clip_id == clip0
        ));
        paint_host_input(
            &mut host,
            &layout,
            StudioInput {
                pointer: [to_time, row_y],
                down: true,
                ..StudioInput::default()
            },
        );
        paint_host_input(
            &mut host,
            &layout,
            StudioInput {
                pointer: [to_time, row_y],
                released: true,
                ..StudioInput::default()
            },
        );
        assert!(host.timeline_drag.is_none());
        let clips = &host.sequence.tracks[sk_track].clips;
        assert!((clips[0].duration_s - 1.0).abs() < 0.03, "{:?}", clips[0]);
        assert!((clips[1].start_s - 1.0).abs() < 0.03, "{:?}", clips[1]);
        assert!((clips[2].start_s - 3.0).abs() < 0.03, "{:?}", clips[2]);
        assert!(host.status_extra.contains("波纹"), "{}", host.status_extra);
        assert_eq!(host.undo_stack.len(), 1);
        assert!(host.undo_sequence());
        assert!((host.sequence.tracks[sk_track].clips[1].start_s - 2.0).abs() < 1e-3);

        // Roll tool: shorten clip0 to 1.5 s and move clip1 so it abuts at 1.5 s,
        // then drag the cut to 1.7 s (left grows, right source offset +0.2 s).
        host.sequence.trim_clip_end(clip0, 1.5);
        host.sequence.move_clip(clip1, 1.5);
        host.sequence.trim_clip_end(clip1, 3.5);
        host.edit_tool = EditTool::Roll;
        let geom = full_geom(&host, &layout);
        let cut_x = time_to_x(&geom, 1.5);
        let target_x = time_to_x(&geom, 1.7);
        paint_host_input(
            &mut host,
            &layout,
            StudioInput {
                pointer: [cut_x, row_y],
                pressed: true,
                down: true,
                ..StudioInput::default()
            },
        );
        assert!(matches!(
            host.timeline_drag,
            Some(TimelineDrag::RollTrim { left_id, right_id, .. })
                if left_id == clip0 && right_id == clip1
        ));
        paint_host_input(
            &mut host,
            &layout,
            StudioInput {
                pointer: [target_x, row_y],
                down: true,
                ..StudioInput::default()
            },
        );
        paint_host_input(
            &mut host,
            &layout,
            StudioInput {
                pointer: [target_x, row_y],
                released: true,
                ..StudioInput::default()
            },
        );
        let clips = &host.sequence.tracks[sk_track].clips;
        assert!((clips[0].duration_s - 1.7).abs() < 0.03, "{:?}", clips[0]);
        assert!((clips[1].start_s - 1.7).abs() < 0.03, "{:?}", clips[1]);
        assert!((clips[1].duration_s - 1.8).abs() < 0.03, "{:?}", clips[1]);
        assert!((host.sequence.clip_source_in(clip1).unwrap() - 0.2).abs() < 0.03);
        assert!(host.status_extra.contains("滚动"), "{}", host.status_extra);
        assert!(host.undo_sequence());
        assert!((host.sequence.clip_source_in(clip1).unwrap()).abs() < 1e-3);

        // Slip tool: drag clip1's body right by 0.5 s -> source offset -0.5 mod 2 = 1.5.
        host.edit_tool = EditTool::Slip;
        let body_x = time_to_x(&geom, 2.5);
        let slip_to = time_to_x(&geom, 3.0);
        paint_host_input(
            &mut host,
            &layout,
            StudioInput {
                pointer: [body_x, row_y],
                pressed: true,
                down: true,
                ..StudioInput::default()
            },
        );
        assert!(matches!(
            host.timeline_drag,
            Some(TimelineDrag::ClipSlip { clip_id, .. }) if clip_id == clip1
        ));
        paint_host_input(
            &mut host,
            &layout,
            StudioInput {
                pointer: [slip_to, row_y],
                down: true,
                ..StudioInput::default()
            },
        );
        paint_host_input(
            &mut host,
            &layout,
            StudioInput {
                pointer: [slip_to, row_y],
                released: true,
                ..StudioInput::default()
            },
        );
        let offset = host.sequence.clip_source_in(clip1).unwrap();
        assert!((offset - 1.5).abs() < 0.05, "offset={offset}");
        assert!(host.status_extra.contains("滑移"), "{}", host.status_extra);
        assert!(host.undo_sequence());
        assert!((host.sequence.clip_source_in(clip1).unwrap()).abs() < 1e-3);

        // Fade curve chip: duplicate the transform clip so it overlaps its
        // original, select the incoming copy and click the `MIX ...` chip in row 2.
        host.edit_tool = EditTool::Normal;
        let transform_row = host
            .sequence
            .tracks
            .iter()
            .position(|track| track.kind == TrackKind::Transform)
            .expect("transform track");
        let transform_clip = host.sequence.tracks[transform_row].clips[0].id;
        host.sequence.select_clip(Some(transform_clip));
        assert!(host.sequence.duplicate_selected_clip());
        let copy_id = host.sequence.selected_clip.expect("duplicate selected");
        assert_eq!(host.sequence.clip_fade_target(copy_id), Some(copy_id));
        let geom = full_geom(&host, &layout);
        // Row-2 tool x math: hx + 2s + 599s (tools before curve) + 45s (curve +
        // gap) + 172s (four edit tool buttons at 40s + 3s gap) = hx + 816s; the
        // fallback "MIX LINEAR" label is 10 chars * 9s + 14s = 104s wide.
        let chip_x = geom.header[0] + (816.0 + 52.0) * s;
        let chip_y = geom.header[1] + 25.0 * s + 9.5 * s;
        paint_host_input(
            &mut host,
            &layout,
            StudioInput {
                pointer: [chip_x, chip_y],
                pressed: true,
                down: true,
                ..StudioInput::default()
            },
        );
        paint_host_input(
            &mut host,
            &layout,
            StudioInput {
                pointer: [chip_x, chip_y],
                released: true,
                ..StudioInput::default()
            },
        );
        assert_eq!(
            host.sequence.clip_fade_curve(copy_id),
            Some(FadeCurve::Smooth)
        );
        assert!(
            host.status_extra.contains("交叉混合曲线"),
            "{}",
            host.status_extra
        );
        assert!(host.undo_sequence());
        assert_eq!(
            host.sequence.clip_fade_curve(copy_id),
            Some(FadeCurve::Linear)
        );
        // The overlap now keeps the overlay layer active.
        assert!(paint_overlay(&mut host, &layout, [10.0, 10.0]));
    }

    #[test]
    fn slide_ripple_all_tracks_and_ripple_delete_work_from_ui() {
        let layout = host_layout(1280.0, 800.0);
        let mut host = EditorHostState::new(None);
        let s = layout.scale;
        assert!(host.sequence.add_actor_track(
            1,
            "Hero",
            [0.0, 1600.0, -6800.0],
            -18.0,
            1.5,
            Some(("SentinelSway", 2.0)),
        ));
        let sk_track = host
            .sequence
            .tracks
            .iter()
            .position(|track| track.kind == TrackKind::Skeleton)
            .expect("skeleton track");
        let clip0 = host.sequence.tracks[sk_track].clips[0].id;
        host.sequence.select_clip(Some(clip0));
        assert!(host.sequence.duplicate_selected_clip());
        let clip1 = host.sequence.selected_clip.expect("first duplicate");
        assert!(host.sequence.duplicate_selected_clip());
        let clip2 = host.sequence.selected_clip.expect("second duplicate");
        // Trim both outer clips below the 2.0 s source duration so the chain
        // has headroom to slide: [0,1.5] [1.5,3.5] [3.5,5.0].
        host.sequence.trim_clip_end(clip0, 1.5);
        host.sequence.move_clip(clip1, 1.5);
        host.sequence.move_clip(clip2, 3.5);
        host.sequence.trim_clip_end(clip2, 5.0);

        // Row-2 Slide button: fourth edit tool at hx + 773s .. 813s.
        let geom = full_geom(&host, &layout);
        let r2_center_y = geom.header[1] + 25.0 * s + 9.5 * s;
        click_host(
            &mut host,
            &layout,
            [geom.header[0] + 793.0 * s, r2_center_y],
        );
        assert_eq!(host.edit_tool, EditTool::Slide);
        assert!(host.status_extra.contains("滑动"), "{}", host.status_extra);
        let sk_row = host
            .sequence
            .tracks
            .iter()
            .position(|track| track.kind == TrackKind::Skeleton)
            .unwrap();
        let row_y = geom.tracks_y + geom.track_h * (sk_row as f32 + 0.5);
        let press = [time_to_x(&geom, 2.5), row_y];
        paint_host_input(
            &mut host,
            &layout,
            StudioInput {
                pointer: press,
                pressed: true,
                down: true,
                ..StudioInput::default()
            },
        );
        assert!(matches!(
            host.timeline_drag,
            Some(TimelineDrag::ClipSlide { clip_id, .. }) if clip_id == clip1
        ));
        let target = [time_to_x(&geom, 3.0), row_y];
        paint_host_input(
            &mut host,
            &layout,
            StudioInput {
                pointer: target,
                down: true,
                ..StudioInput::default()
            },
        );
        paint_host_input(
            &mut host,
            &layout,
            StudioInput {
                pointer: target,
                released: true,
                ..StudioInput::default()
            },
        );
        let clips = &host.sequence.tracks[sk_row].clips;
        assert!((clips[0].duration_s - 2.0).abs() < 0.04, "{:?}", clips[0]);
        assert!((clips[1].start_s - 2.0).abs() < 0.04, "{:?}", clips[1]);
        assert!((clips[1].duration_s - 2.0).abs() < 1e-3);
        assert!((clips[2].start_s - 4.0).abs() < 0.04, "{:?}", clips[2]);
        assert!((clips[2].duration_s - 1.0).abs() < 0.04, "{:?}", clips[2]);
        assert!(host.status_extra.contains("滑动"), "{}", host.status_extra);
        assert!(host.undo_sequence());
        assert!((host.sequence.tracks[sk_row].clips[1].start_s - 1.5).abs() < 1e-3);
        assert!((host.sequence.tracks[sk_row].clips[0].duration_s - 1.5).abs() < 1e-3);

        // Click the Ripple tool button (hx + 644s .. 684s).
        click_host(
            &mut host,
            &layout,
            [geom.header[0] + 664.0 * s, r2_center_y],
        );
        assert_eq!(host.edit_tool, EditTool::Ripple);
        // Move the transform clip so it starts at clip0's end (other track follower).
        let tr_track = host
            .sequence
            .tracks
            .iter()
            .position(|track| track.kind == TrackKind::Transform)
            .expect("transform track");
        let transform_clip = host.sequence.tracks[tr_track].clips[0].id;
        host.sequence.move_clip(transform_clip, 1.5);
        let geom = full_geom(&host, &layout);
        let edge = [time_to_x(&geom, 1.5) - 2.0 * s, row_y];
        paint_host_input(
            &mut host,
            &layout,
            StudioInput {
                pointer: edge,
                pressed: true,
                down: true,
                shift_down: true,
                ..StudioInput::default()
            },
        );
        assert!(matches!(
            host.timeline_drag,
            Some(TimelineDrag::ClipRipple {
                clip_id,
                all_tracks: true,
                ..
            }) if clip_id == clip0
        ));
        let shrink_to = [time_to_x(&geom, 1.0), row_y];
        paint_host_input(
            &mut host,
            &layout,
            StudioInput {
                pointer: shrink_to,
                down: true,
                shift_down: true,
                ..StudioInput::default()
            },
        );
        paint_host_input(
            &mut host,
            &layout,
            StudioInput {
                pointer: shrink_to,
                released: true,
                ..StudioInput::default()
            },
        );
        let clips = &host.sequence.tracks[sk_row].clips;
        assert!((clips[0].duration_s - 1.0).abs() < 0.04, "{:?}", clips[0]);
        assert!((clips[1].start_s - 1.0).abs() < 0.04, "{:?}", clips[1]);
        assert!((clips[2].start_s - 3.0).abs() < 0.04, "{:?}", clips[2]);
        let follower = host.sequence.tracks[tr_track]
            .clips
            .iter()
            .find(|clip| clip.id == transform_clip)
            .unwrap();
        assert!(
            (follower.start_s - 1.0).abs() < 0.04,
            "cross-track follower start={}",
            follower.start_s
        );
        assert!(host.status_extra.contains("全轨"), "{}", host.status_extra);
        assert!(host.undo_sequence());
        assert!((host.sequence.tracks[sk_row].clips[1].start_s - 1.5).abs() < 1e-3);
        let follower = host.sequence.tracks[tr_track]
            .clips
            .iter()
            .find(|clip| clip.id == transform_clip)
            .unwrap();
        assert!((follower.start_s - 1.5).abs() < 1e-3);

        // Right-click clip0 -> context menu -> 波纹删除剪辑.
        let geom = full_geom(&host, &layout);
        let rc = [time_to_x(&geom, 0.5), row_y];
        paint_host_input(
            &mut host,
            &layout,
            StudioInput {
                pointer: rc,
                right_pressed: true,
                right_down: true,
                ..StudioInput::default()
            },
        );
        let target = host.timeline_menu.clone().expect("context menu");
        assert_eq!(host.sequence.selected_clip, Some(clip0));
        let entries = host.timeline_menu_entries(&target);
        let (menu_rect, rects) = timeline_menu_layout(&layout, target.anchor, &entries);
        assert!(menu_rect[1] >= layout.timeline[1] + 3.0 * s);
        assert!(menu_rect[1] + menu_rect[3] <= layout.timeline[1] + layout.timeline[3] - 3.0 * s);
        let index = entries
            .iter()
            .position(|entry| entry.action == Some(TimelineMenuAction::RippleDeleteClip))
            .expect("ripple delete entry");
        assert!(entries[index].enabled);
        assert_eq!(entries[index].label, "波纹删除剪辑");
        let item = rects[index];
        click_host(
            &mut host,
            &layout,
            [item[0] + item[2] * 0.5, item[1] + item[3] * 0.5],
        );
        assert!(host.timeline_menu.is_none());
        assert!(
            host.status_extra.contains("波纹删除"),
            "{}",
            host.status_extra
        );
        assert!(
            host.sequence.tracks[sk_row]
                .clips
                .iter()
                .all(|clip| clip.id != clip0),
            "clip0 deleted"
        );
        let clips = &host.sequence.tracks[sk_row].clips;
        assert!((clips[0].start_s - 0.0).abs() < 1e-3, "{:?}", clips[0]);
        assert!((clips[1].start_s - 2.0).abs() < 1e-3, "{:?}", clips[1]);
        let follower = host.sequence.tracks[tr_track]
            .clips
            .iter()
            .find(|clip| clip.id == transform_clip)
            .unwrap();
        assert!((follower.start_s - 0.0).abs() < 1e-3);
        assert!(host.undo_sequence());
        assert!(
            host.sequence.tracks[sk_row]
                .clips
                .iter()
                .any(|clip| clip.id == clip0)
        );
    }

    #[test]
    fn audio_button_and_curve_template_chips_work_from_ui() {
        let layout = host_layout(1280.0, 800.0);
        let mut host = EditorHostState::new(None);
        let s = layout.scale;
        host.sequence.seek(1.0);
        let geom = full_geom(&host, &layout);
        // Row 3 without a font: 2s start + 51+39+47+51+43 (snap chips) = 233s,
        // then the "NO KEY SELECTED" badge + 10s, then the +AUDIO button (44s).
        let badge_w = fallback_width("NO KEY SELECTED", 9.0 * s);
        let audio_x = geom.header[0] + 233.0 * s + badge_w + 10.0 * s + 22.0 * s;
        let audio_y = geom.header[1] + 55.0 * s;
        click_host(&mut host, &layout, [audio_x, audio_y]);
        assert!(
            host.status_extra.contains("已添加音频剪辑"),
            "{}",
            host.status_extra
        );
        assert!(host.status_extra.contains("sentinel_hum"));
        let audio_clip = host
            .sequence
            .tracks
            .iter()
            .find(|track| track.kind == TrackKind::Audio)
            .and_then(|track| track.clips.first())
            .cloned()
            .expect("audio clip added from toolbar");
        assert_eq!(audio_clip.name, "sentinel_hum");
        assert!(
            (audio_clip.start_s - 1.0).abs() < 0.06,
            "start={}",
            audio_clip.start_s
        );
        assert!((audio_clip.duration_s - 1.0).abs() < 1e-3);
        assert_eq!(host.sequence.selected_clip, Some(audio_clip.id));
        // Waveform peaks are available for the drawn clip name.
        let peaks = crate::slice_audio::waveform_peaks("sentinel_hum").expect("peaks");
        assert_eq!(peaks.len(), crate::slice_audio::WAVEFORM_BUCKETS);
        assert!(peaks.iter().any(|peak| *peak > 0.5));
        assert!(crate::slice_audio::waveform_peaks("collect").is_some());
        assert!(crate::slice_audio::waveform_peaks("missing_clip").is_none());
        // Paint the lane view with the audio waveform track (no panic, geometry
        // grows a row while all tracks stay visible at 1280x800).
        let geom = full_geom(&host, &layout);
        assert!(geom.visible_tracks >= 3);
        assert!(geom.visible_tracks <= host.sequence.tracks.len());
        paint_host(&mut host, &layout, [5.0, 5.0], false, false, false);
        // Second click cycles to the next synthetic clip on the audio track.
        click_host(&mut host, &layout, [audio_x, audio_y]);
        let audio_clips: Vec<String> = host
            .sequence
            .tracks
            .iter()
            .filter(|track| track.kind == TrackKind::Audio)
            .flat_map(|track| track.clips.iter().map(|clip| clip.name.clone()))
            .collect();
        assert_eq!(audio_clips.len(), 2, "{audio_clips:?}");
        assert!(audio_clips.contains(&"win".to_owned()), "{audio_clips:?}");
        assert!(host.undo_sequence());
        assert!(host.undo_sequence());
        assert!(
            host.sequence
                .tracks
                .iter()
                .all(|track| track.kind != TrackKind::Audio),
            "undo removes the audio track again"
        );

        // Curve editor: select key 1 of the transform clip, click 钳制 then cycle
        // the template chip through all six presets.
        host.toggle_curve_mode();
        assert!(host.curve_mode);
        let clip = host.selected_curve_clip().expect("transform clip");
        host.selected_keys = vec![(clip.id, 1)];
        let centers = |host: &EditorHostState| -> ([f32; 2], [f32; 2]) {
            let geom = full_geom(host, &layout);
            let (top_bar, _) = curve_editor_layout(&geom, &layout);
            let chip_y = top_bar[1] + top_bar[3] * 0.5;
            let mut x = top_bar[0];
            for label in clip.kind.channel_labels() {
                let w = (fallback_width(label, 8.6 * s) + 12.0 * s).max(30.0 * s);
                x += w + 3.0 * s;
            }
            let mut mode_x = x + 8.0 * s;
            let mut auto_center = 0.0;
            for mode in [
                KeyInterp::Linear,
                KeyInterp::Stepped,
                KeyInterp::Ease,
                KeyInterp::Bezier,
                KeyInterp::AutoClamped,
            ] {
                let w = (fallback_width(mode.label(false), 8.6 * s) + 12.0 * s).max(32.0 * s);
                if mode == KeyInterp::AutoClamped {
                    auto_center = mode_x + w * 0.5;
                }
                mode_x += w + 3.0 * s;
            }
            let tpl_label = format!("TPL {}", host.curve_template.label(false));
            let tpl_w = (fallback_width(&tpl_label, 8.6 * s) + 12.0 * s).max(40.0 * s);
            let tpl_x = mode_x + 4.0 * s;
            ([auto_center, chip_y], [tpl_x + tpl_w * 0.5, chip_y])
        };
        let (auto_pos, _) = centers(&host);
        click_host(&mut host, &layout, auto_pos);
        assert_eq!(
            host.sequence.key_interp(clip.id, 1),
            Some(KeyInterp::AutoClamped)
        );
        assert!(host.status_extra.contains("钳制"), "{}", host.status_extra);
        assert!(
            host.sequence
                .auto_clamped_handle(clip.id, 1, 0, true)
                .is_some()
        );
        // Rendering derived auto-clamped handles must not panic.
        paint_host(&mut host, &layout, [5.0, 5.0], false, false, false);
        for _ in 0..5 {
            let (_, tpl_pos) = centers(&host);
            click_host(&mut host, &layout, tpl_pos);
        }
        assert_eq!(host.curve_template, CurveTemplate::AutoClamped);
        assert_eq!(
            host.sequence.key_interp(clip.id, 1),
            Some(KeyInterp::AutoClamped)
        );
        assert!(
            host.status_extra.contains("曲线模板"),
            "{}",
            host.status_extra
        );
        // With no selected keys the template applies to every keyframe.
        host.selected_keys.clear();
        let (_, tpl_pos) = centers(&host);
        click_host(&mut host, &layout, tpl_pos);
        assert_eq!(host.curve_template, CurveTemplate::Linear);
        for index in 0..clip.kind.key_count() {
            assert_eq!(
                host.sequence.key_interp(clip.id, index),
                Some(KeyInterp::Linear),
                "key {index}"
            );
        }
        assert!(host.status_extra.contains("全部"), "{}", host.status_extra);
        let (_, tpl_pos) = centers(&host);
        click_host(&mut host, &layout, tpl_pos);
        assert_eq!(host.curve_template, CurveTemplate::Smooth);
        assert_eq!(host.sequence.key_interp(clip.id, 0), Some(KeyInterp::Ease));
        assert_eq!(host.sequence.key_interp(clip.id, 4), Some(KeyInterp::Ease));
        assert!(host.undo_sequence());
        assert_eq!(
            host.sequence.key_interp(clip.id, 0),
            Some(KeyInterp::Linear)
        );
    }

    #[test]
    fn timeline_tracks_and_top_bar_modes_fit_compact_windows() {
        for (w, h) in [(720.0, 520.0), (1024.0, 768.0), (1280.0, 800.0)] {
            let layout = host_layout(w, h);
            let s = layout.scale;
            let geom = timeline_geometry(&layout, 3, 0.0, 8.0, 8.0);
            assert_eq!(geom.visible_tracks, 3);
            let panel_bottom = layout.timeline[1] + layout.timeline[3];
            let tracks_bottom = geom.tracks_y + 3.0 * geom.track_h;
            assert!(
                tracks_bottom <= panel_bottom - 10.0 * s + 0.01,
                "{w}x{h}: tracks end {tracks_bottom} past panel bottom {panel_bottom} (track_h={})",
                geom.track_h
            );
            assert!(geom.track_h >= 22.0 * s - 0.01);
            // The three mode pills, search capsule and low-motion button never
            // overlap on the top bar, including the compact 720x520 layout.
            let stage = crate::studio::StageLayout {
                width: w,
                height: h,
                scale: s,
                top_bar: layout.top_bar,
                left: layout.assets,
                right: layout.inspector,
                bottom: [0.0; 4],
            };
            let search = crate::studio::search_box_rect(&stage);
            let modes_x = layout.top_bar[0] + if w < 1000.0 { 98.0 } else { 132.0 } * s;
            let mode_w = 46.0 * s;
            let modes_end = modes_x + 3.0 * mode_w + 2.0 * 3.0 * s;
            assert!(
                search[0] >= modes_end + 6.0 * s,
                "{w}x{h}: search overlaps modes"
            );
            let low_x = layout.top_bar[0] + layout.top_bar[2] - 8.0 * s - 58.0 * s;
            assert!(
                search[0] + search[2] <= low_x,
                "{w}x{h}: search overlaps low-motion button"
            );
            assert!(search[3] >= 22.0, "{w}x{h}: search capsule too short");
        }
    }

    #[test]
    fn exhibit_hall_opens_from_top_bar_and_switches_icons_components_and_audio() {
        let layout = host_layout(1280.0, 800.0);
        let mut host = EditorHostState::new(None);
        let s = layout.scale;
        // Third top-bar mode button: 编辑 / 展台 / 展馆.
        let top = layout.top_bar;
        let modes_x = top[0] + 132.0 * s;
        let mode_w = 46.0 * s;
        let exhibit_btn = [
            modes_x + 2.0 * (mode_w + 3.0 * s) + mode_w * 0.5,
            top[1] + top[3] * 0.5,
        ];
        click_host(&mut host, &layout, exhibit_btn);
        assert_eq!(host.studio.mode(), crate::studio::EditorMode::Exhibit);
        assert!(
            host.studio.status().contains("展馆"),
            "{}",
            host.studio.status()
        );
        // Render a hall frame headlessly (no viewport child window needed).
        paint_host(&mut host, &layout, [5.0, 5.0], false, false, false);

        // Category grid inside the left panel: 2 columns.
        let left = layout.assets;
        let pad = 12.0 * s;
        let gap = 3.0 * s;
        let chip_h = 19.5 * s;
        let cw = (left[2] - 2.0 * pad - gap) * 0.5;
        let cat_y0 = left[1] + pad + 21.0 * s;
        let cat_center = |index: usize| -> [f32; 2] {
            let col = index % 2;
            let row = index / 2;
            [
                left[0] + pad + col as f32 * (cw + gap) + cw * 0.5,
                cat_y0 + row as f32 * (chip_h + gap) + chip_h * 0.5,
            ]
        };
        // 图标馆 (index 2) -> first icon selected.
        click_host(&mut host, &layout, cat_center(2));
        assert_eq!(
            host.studio.hall().category(),
            crate::exhibit::ExhibitCategory::Icon
        );
        assert_eq!(host.studio.hall().selected_id(), "icon.crystal");
        // Second list row = icon.shield.
        let list_y = cat_y0 + 5.0 * (chip_h + gap) + 4.0 * s;
        let row_h = 30.0 * s;
        let row1 = [
            left[0] + left[2] * 0.5,
            list_y + 4.0 * s + (row_h + 2.0 * s) + row_h * 0.5,
        ];
        click_host(&mut host, &layout, row1);
        assert_eq!(host.studio.hall().selected_id(), "icon.shield");
        // Stage size brick 24px (first brick) updates the icon lab size.
        let content = layout.viewport_content;
        let stage_s = (content[3] / 360.0).clamp(0.55, 1.9);
        let stage_content = [
            content[0] + 14.0 * stage_s,
            content[1] + 31.0 * stage_s,
            content[2] - 28.0 * stage_s,
            content[3] - 49.0 * stage_s,
        ];
        let sizes = crate::exhibit::IconLab::SIZES;
        let brick_gap = 6.0 * stage_s;
        let brick_w = ((stage_content[2] - brick_gap * (sizes.len() as f32 - 1.0))
            / sizes.len() as f32)
            .max(30.0 * stage_s);
        let brick_y = stage_content[1] + stage_content[3] - 70.0 * stage_s;
        let brick0 = [stage_content[0] + brick_w * 0.5, brick_y + 26.0 * stage_s];
        let before_size = host.studio.hall().icon_lab.size;
        click_host(&mut host, &layout, brick0);
        assert_eq!(host.studio.hall().icon_lab.size, 24);
        assert_ne!(before_size, 24);
        assert!(
            host.studio.status().contains("图标尺寸"),
            "{}",
            host.studio.status()
        );

        // 组件馆 (index 4): click the "按下" cell (index 2) in the 4×2 matrix.
        click_host(&mut host, &layout, cat_center(4));
        assert_eq!(host.studio.hall().selected_id(), "component.button");
        let cells_gap = 6.0 * stage_s;
        let cols = if stage_content[2] >= 430.0 * stage_s {
            4usize
        } else {
            2usize
        };
        let rows = 8usize.div_ceil(cols);
        let cell_w = (stage_content[2] - cells_gap * (cols as f32 - 1.0)) / cols as f32;
        let cell_h = (stage_content[3] - cells_gap * (rows as f32 - 1.0)) / rows as f32;
        let cell_center = |index: usize| -> [f32; 2] {
            let col = index % cols;
            let row = index / cols;
            [
                stage_content[0] + col as f32 * (cell_w + cells_gap) + cell_w * 0.5,
                stage_content[1] + row as f32 * (cell_h + cells_gap) + cell_h * 0.5,
            ]
        };
        click_host(&mut host, &layout, cell_center(2));
        assert_eq!(
            host.studio.hall().component_state,
            crate::exhibit::ComponentState::Pressed
        );
        assert!(
            host.studio.status().contains("按下"),
            "{}",
            host.studio.status()
        );
        paint_host(&mut host, &layout, [5.0, 5.0], false, false, false);

        // 音频馆 (index 7): select audio.collect and audition/paint it.
        click_host(&mut host, &layout, cat_center(7));
        assert_eq!(host.studio.hall().selected_id(), "audio.sentinel-hum");
        let row2 = [
            left[0] + left[2] * 0.5,
            list_y + 4.0 * s + 1.0 * (row_h + 2.0 * s) + row_h * 0.5,
        ];
        click_host(&mut host, &layout, row2);
        assert_eq!(host.studio.hall().selected_id(), "audio.collect");
        assert!(host.studio.hall_mut().audio_trigger());
        assert!(host.studio.hall().audio_playing());
        host.studio.advance_actions(0.05);
        assert!(host.studio.hall().audio_progress() > 0.0);
        paint_host(&mut host, &layout, [5.0, 5.0], false, false, false);
        assert!(host.studio.hall().audio_peak() > 0.0);

        // 材质馆 (index 3): apply preset through the primary inspector action later;
        // here verify category switch and rendering of the material stage.
        click_host(&mut host, &layout, cat_center(3));
        assert_eq!(host.studio.hall().selected_id(), "material.regular");
        paint_host(&mut host, &layout, [5.0, 5.0], false, false, false);

        // Back to 编辑 via the first mode button.
        click_host(
            &mut host,
            &layout,
            [modes_x + mode_w * 0.5, top[1] + top[3] * 0.5],
        );
        assert_eq!(host.studio.mode(), crate::studio::EditorMode::Edit);
    }

    #[test]
    fn video_button_avi_import_filmstrip_and_video_hall_work() {
        let layout = host_layout(1280.0, 800.0);
        let mut host = EditorHostState::new(None);
        let s = layout.scale;
        let geom = full_geom(&host, &layout);
        // Row 3: +视频 sits right after +音频 (separated by gap + half width).
        let badge_w = fallback_width("NO KEY SELECTED", 9.0 * s);
        let audio_x = geom.header[0] + 233.0 * s + badge_w + 10.0 * s + 22.0 * s;
        let video_x = audio_x + 47.0 * s;
        let video_y = geom.header[1] + 55.0 * s;
        click_host(&mut host, &layout, [video_x, video_y]);
        assert_eq!(host.studio.video_library().len(), 1);
        assert!(
            host.status_extra.contains("已添加视频剪辑"),
            "{}",
            host.status_extra
        );
        let video_track = host
            .sequence
            .tracks
            .iter()
            .find(|track| track.kind == TrackKind::Video)
            .expect("video track");
        assert_eq!(video_track.clips.len(), 1);
        assert_eq!(video_track.clips[0].name, "sentinel_demo");
        assert!((video_track.clips[0].duration_s - 2.0).abs() < 0.01);
        // A decoded MJPEG AVI from the bundled asset imports and is added by id.
        let avi_path = crate::assets::asset_root().join("videos/sentinel_scan.avi");
        assert!(avi_path.is_file(), "missing {}", avi_path.display());
        let summary = host
            .studio
            .import_video_path(&avi_path)
            .expect("import avi");
        assert_eq!(summary.codec, "mjpeg");
        assert_eq!(summary.container, "avi");
        assert_eq!((summary.width, summary.height), (320, 180));
        assert_eq!(summary.frame_count, 24);
        assert_eq!(host.studio.video_library().len(), 2);
        host.sequence.seek(0.5);
        let avi_clip = host
            .add_video_asset_to_timeline(&summary.id)
            .expect("avi timeline clip");
        assert!(
            host.status_extra.contains("已添加视频剪辑"),
            "{}",
            host.status_extra
        );
        let clip = host
            .sequence
            .tracks
            .iter()
            .flat_map(|track| track.clips.iter())
            .find(|clip| clip.id == avi_clip)
            .expect("added clip");
        assert_eq!(clip.start_s, 0.5);
        // Painting the timeline emits decoded filmstrip thumbnail images.
        let images = paint_host_images(
            &mut host,
            &layout,
            StudioInput {
                pointer: [5.0, 5.0],
                ..StudioInput::default()
            },
        );
        assert!(!images.is_empty(), "filmstrip thumbnails expected");
        for image in &images {
            assert!(image.width > 0 && image.height > 0);
            assert_eq!(
                image.rgba8.len(),
                image.width as usize * image.height as usize * 4
            );
        }
        // Undo removes the AVI clip but keeps the decoded library asset.
        let video_clip_count = |host: &EditorHostState| -> usize {
            host.sequence
                .tracks
                .iter()
                .filter(|track| track.kind == TrackKind::Video)
                .map(|track| track.clips.len())
                .sum()
        };
        assert_eq!(video_clip_count(&host), 2);
        assert!(host.undo_sequence());
        assert_eq!(video_clip_count(&host), 1);
        assert_eq!(host.studio.video_library().len(), 2);

        // Exhibit hall video category lists both videos and plays/seeks.
        host.studio.set_mode(crate::studio::EditorMode::Exhibit);
        assert_eq!(
            host.studio
                .hall()
                .category_count(crate::exhibit::ExhibitCategory::Video),
            2
        );
        let video_item = host
            .studio
            .hall()
            .items()
            .iter()
            .find(|item| matches!(item.kind, crate::exhibit::ExhibitKind::Video { .. }))
            .map(|item| item.id.clone())
            .expect("video exhibit item");
        assert!(host.studio.hall_mut().select(&video_item));
        assert!(host.studio.hall().selected_video_id().is_some());
        assert!(host.studio.hall_mut().video_trigger());
        let before = host.studio.hall().video_progress();
        host.studio.advance_actions(0.05);
        assert!(host.studio.hall().video_progress() > before);
        let hall_images = paint_host_images(
            &mut host,
            &layout,
            StudioInput {
                pointer: [5.0, 5.0],
                ..StudioInput::default()
            },
        );
        assert!(
            hall_images.len() >= 2,
            "video preview plus filmstrip thumbnails expected, got {}",
            hall_images.len()
        );
        // Back to edit renders normally again.
        host.studio.set_mode(crate::studio::EditorMode::Edit);
        let _ = paint_host_images(
            &mut host,
            &layout,
            StudioInput {
                pointer: [5.0, 5.0],
                ..StudioInput::default()
            },
        );
    }
}
