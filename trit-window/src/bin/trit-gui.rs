//! `trit-gui` — AI bridge for the TRIT editor timeline.
//!
//! Two modes sharing one dispatcher:
//!
//! - `trit-gui mcp [--root <dir>]` — Model Context Protocol (JSON-RPC 2.0 over
//!   stdio) server exposing timeline tools: state/sample, JSON load/save,
//!   playhead, keyframe upsert/interp, curve templates, fade curves, clip
//!   move/trim/split/duplicate/delete, audio clips, ripple trim (single track
//!   or all tracks), ripple delete, roll cut, slip and slide.
//! - `trit-gui call <tool> [json-args] [--root <dir>]` — one-shot CLI for
//!   scripts and agents.
//!
//! Operations are deterministic and validated by the same `AnimationSequence`
//! code used by the editor; stdout is reserved for protocol responses and
//! diagnostics go to stderr.

use std::io::{BufRead, Write};
use std::path::PathBuf;

use serde_json::{Value, json};
use trit_window::animation_sequence::{
    AnimationSequence, CameraKey, ClipKind, CurveTemplate, FadeCurve, KeyInterp, TransformKey,
};
use trit_window::editor_protocol::ViewportCamera;

const PROTOCOL_VERSION: &str = "2024-11-05";
const DEFAULT_SEQUENCE_REL: &str = "assets/animations/studio_sequence.motion.json";

struct Session {
    root: PathBuf,
    path: PathBuf,
    sequence: AnimationSequence,
    dirty: bool,
}

impl Session {
    fn open(root: PathBuf) -> Self {
        let path = root.join(DEFAULT_SEQUENCE_REL);
        let (sequence, dirty) = if path.is_file() {
            match std::fs::read_to_string(&path)
                .map_err(|error| error.to_string())
                .and_then(|text| AnimationSequence::from_json(&text))
            {
                Ok(sequence) => (sequence, false),
                Err(error) => {
                    eprintln!("trit-gui: failed to load {}: {error}", path.display());
                    (default_sequence(), true)
                }
            }
        } else {
            (default_sequence(), true)
        };
        Self {
            root,
            path,
            sequence,
            dirty,
        }
    }

    fn default_sequence(&self) -> AnimationSequence {
        default_sequence()
    }
}

fn default_sequence() -> AnimationSequence {
    AnimationSequence::new_default(
        1,
        [0.0, 1600.0, -6800.0],
        -18.0,
        1.5,
        Some(("SentinelSway", 2.0)),
    )
}

fn parse_interp(value: Option<&Value>) -> Result<KeyInterp, String> {
    match value.and_then(Value::as_str).unwrap_or("linear") {
        "linear" => Ok(KeyInterp::Linear),
        "stepped" | "step" => Ok(KeyInterp::Stepped),
        "ease" => Ok(KeyInterp::Ease),
        "bezier" => Ok(KeyInterp::Bezier),
        "auto_clamped" | "clamp" | "clamped" => Ok(KeyInterp::AutoClamped),
        other => Err(format!(
            "unknown interp {other:?} (linear|stepped|ease|bezier|auto_clamped)"
        )),
    }
}

fn parse_template(value: Option<&Value>) -> Result<CurveTemplate, String> {
    match value.and_then(Value::as_str) {
        Some("linear") => Ok(CurveTemplate::Linear),
        Some("smooth") => Ok(CurveTemplate::Smooth),
        Some("ease_out") => Ok(CurveTemplate::EaseOut),
        Some("bounce") => Ok(CurveTemplate::Bounce),
        Some("stepped") | Some("step") => Ok(CurveTemplate::Stepped),
        Some("auto_clamped") | Some("clamp") => Ok(CurveTemplate::AutoClamped),
        other => Err(format!(
            "unknown template {other:?} (linear|smooth|ease_out|bounce|stepped|auto_clamped)"
        )),
    }
}

fn parse_curve(value: Option<&Value>, key: &str) -> Result<FadeCurve, String> {
    match value.and_then(Value::as_str).unwrap_or("linear") {
        "linear" => Ok(FadeCurve::Linear),
        "smooth" => Ok(FadeCurve::Smooth),
        "ease_in" => Ok(FadeCurve::EaseIn),
        "ease_out" => Ok(FadeCurve::EaseOut),
        other => Err(format!(
            "unknown {key} {other:?} (linear|smooth|ease_in|ease_out)"
        )),
    }
}

fn arg<'a>(arguments: &'a Value, name: &str) -> Result<&'a Value, String> {
    arguments
        .get(name)
        .ok_or_else(|| format!("missing argument {name:?}"))
}

fn arg_u64(arguments: &Value, name: &str) -> Result<u64, String> {
    arg(arguments, name)?
        .as_u64()
        .ok_or_else(|| format!("argument {name:?} must be a non-negative integer"))
}

fn arg_usize(arguments: &Value, name: &str) -> Result<usize, String> {
    arg(arguments, name)?
        .as_u64()
        .map(|value| value as usize)
        .ok_or_else(|| format!("argument {name:?} must be a non-negative integer"))
}

fn arg_f32(arguments: &Value, name: &str, default: Option<f32>) -> Result<f32, String> {
    match arguments.get(name) {
        Some(value) => value
            .as_f64()
            .map(|number| number as f32)
            .filter(|number| number.is_finite())
            .ok_or_else(|| format!("argument {name:?} must be a finite number")),
        None => default.ok_or_else(|| format!("missing argument {name:?}")),
    }
}

fn arg_vec3(arguments: &Value, name: &str) -> Result<[f32; 3], String> {
    let array = arg(arguments, name)?
        .as_array()
        .ok_or_else(|| format!("argument {name:?} must be an array of 3 numbers"))?;
    if array.len() != 3 {
        return Err(format!("argument {name:?} must have 3 numbers"));
    }
    let mut out = [0.0_f32; 3];
    for (slot, value) in out.iter_mut().zip(array) {
        *slot = value
            .as_f64()
            .map(|number| number as f32)
            .filter(|number| number.is_finite())
            .ok_or_else(|| format!("argument {name:?} must contain finite numbers"))?;
    }
    Ok(out)
}

fn clip_summary(sequence: &AnimationSequence, clip_id: u64) -> Value {
    let Some((track_index, clip_index)) = sequence.find_clip(clip_id) else {
        return Value::Null;
    };
    let Some(clip) = sequence
        .tracks
        .get(track_index)
        .and_then(|track| track.clips.get(clip_index))
    else {
        return Value::Null;
    };
    let kind = match &clip.kind {
        ClipKind::Skeleton {
            actor_id,
            clip_name,
            source_duration_s,
            source_in_s,
        } => json!({
            "type": "skeleton",
            "actor_id": actor_id,
            "clip_name": clip_name,
            "source_duration_s": source_duration_s,
            "source_in_s": source_in_s,
        }),
        ClipKind::Transform { actor_id, keys } => json!({
            "type": "transform",
            "actor_id": actor_id,
            "key_count": keys.len(),
        }),
        ClipKind::Camera { keys } => json!({
            "type": "camera",
            "key_count": keys.len(),
        }),
        ClipKind::Audio {
            clip_name,
            source_duration_s,
            source_in_s,
        } => json!({
            "type": "audio",
            "clip_name": clip_name,
            "source_duration_s": source_duration_s,
            "source_in_s": source_in_s,
        }),
        ClipKind::Video {
            clip_name,
            source_duration_s,
            source_in_s,
        } => json!({
            "type": "video",
            "clip_name": clip_name,
            "source_duration_s": source_duration_s,
            "source_in_s": source_in_s,
        }),
    };
    json!({
        "id": clip.id,
        "name": clip.name,
        "track_id": sequence.tracks[track_index].id,
        "start_s": clip.start_s,
        "duration_s": clip.duration_s,
        "end_s": clip.end_s(),
        "fade_curve": clip.fade_curve,
        "kind": kind,
    })
}

fn timeline_state(session: &Session) -> Value {
    let tracks: Vec<Value> = session
        .sequence
        .tracks
        .iter()
        .map(|track| {
            let clips: Vec<Value> = track
                .clips
                .iter()
                .filter_map(|clip| {
                    let summary = clip_summary(&session.sequence, clip.id);
                    (!summary.is_null()).then_some(summary)
                })
                .collect();
            json!({
                "id": track.id,
                "name": track.name,
                "kind": track.kind,
                "actor_id": track.actor_id,
                "clips": clips,
            })
        })
        .collect();
    json!({
        "path": session.path.display().to_string(),
        "root": session.root.display().to_string(),
        "dirty": session.dirty,
        "duration_s": session.sequence.duration_s,
        "playhead_s": session.sequence.playhead_s,
        "playing": session.sequence.playing,
        "looped": session.sequence.looped,
        "speed": session.sequence.speed,
        "selected_clip": session.sequence.selected_clip,
        "tracks": tracks,
    })
}

fn timeline_sample(session: &Session) -> Value {
    let sample = session.sequence.sample();
    json!({
        "playhead_s": session.sequence.playhead_s,
        "skeleton": sample.skeleton.map(|(actor_id, time_s)| json!({
            "actor_id": actor_id, "time_s": time_s,
        })),
        "skeleton_blend": sample.skeleton_blend.map(|blend| json!({
            "actor_id": blend.actor_id,
            "clip_a": blend.clip_a,
            "clip_b": blend.clip_b,
            "time_a_s": blend.time_a_s,
            "time_b_s": blend.time_b_s,
            "weight_b": blend.weight_b,
            "pose_count": blend.pose_count,
            "poses": blend.active_poses().iter().map(|pose| json!({
                "clip_id": pose.clip_id,
                "time_s": pose.time_s,
                "weight": pose.weight,
            })).collect::<Vec<_>>(),
        })),
        "transforms": sample.transforms.iter().map(|transform| json!({
            "actor_id": transform.actor_id,
            "position_mm": transform.position_mm,
            "yaw_deg": transform.yaw_deg,
            "scale": transform.scale,
        })).collect::<Vec<_>>(),
        "camera": sample.camera.map(|camera| json!({
            "target_mm": camera.target_mm,
            "yaw_deg": camera.yaw_deg,
            "pitch_deg": camera.pitch_deg,
            "distance_mm": camera.distance_mm,
        })),
    })
}

fn tool_state(_session: &mut Session, arguments: &Value) -> Result<Value, String> {
    let _ = arguments;
    Ok(timeline_state(_session))
}

fn tool_sample(session: &mut Session, arguments: &Value) -> Result<Value, String> {
    if let Some(time_s) = arguments.get("time_s").and_then(Value::as_f64) {
        session.sequence.seek(time_s as f32);
    }
    Ok(timeline_sample(session))
}

fn tool_load(session: &mut Session, arguments: &Value) -> Result<Value, String> {
    let path = match arguments.get("path").and_then(Value::as_str) {
        Some(relative) => session.root.join(relative),
        None => session.path.clone(),
    };
    let text = std::fs::read_to_string(&path)
        .map_err(|error| format!("read {}: {error}", path.display()))?;
    let sequence = AnimationSequence::from_json(&text)?;
    session.sequence = sequence;
    session.path = path;
    session.dirty = false;
    Ok(json!({ "loaded": true, "state": timeline_state(session) }))
}

fn tool_save(session: &mut Session, arguments: &Value) -> Result<Value, String> {
    let path = match arguments.get("path").and_then(Value::as_str) {
        Some(relative) => session.root.join(relative),
        None => session.path.clone(),
    };
    let text = session.sequence.to_json()?;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| format!("create {}: {error}", parent.display()))?;
    }
    let temp = path.with_extension("motion.json.tmp");
    std::fs::write(&temp, text.as_bytes())
        .map_err(|error| format!("write {}: {error}", temp.display()))?;
    std::fs::rename(&temp, &path).map_err(|error| format!("rename {}: {error}", path.display()))?;
    session.path = path;
    session.dirty = false;
    Ok(json!({
        "saved": true,
        "path": session.path.display().to_string(),
        "bytes": text.len(),
    }))
}

fn tool_reset(session: &mut Session, _arguments: &Value) -> Result<Value, String> {
    session.sequence = session.default_sequence();
    session.dirty = true;
    Ok(timeline_state(session))
}

fn tool_set_playhead(session: &mut Session, arguments: &Value) -> Result<Value, String> {
    let time_s = arg_f32(arguments, "time_s", None)?;
    session.sequence.seek(time_s);
    session.dirty = true;
    Ok(json!({ "playhead_s": session.sequence.playhead_s }))
}

fn tool_select_clip(session: &mut Session, arguments: &Value) -> Result<Value, String> {
    let clip_id = match arguments.get("clip_id").and_then(Value::as_u64) {
        Some(id) => Some(id),
        None if arguments.get("clip_id").is_some_and(Value::is_null) => None,
        None => return Err("missing argument \"clip_id\" (number or null)".to_owned()),
    };
    if let Some(id) = clip_id
        && session.sequence.find_clip(id).is_none()
    {
        return Err(format!("unknown clip {id}"));
    }
    session.sequence.select_clip(clip_id);
    Ok(json!({ "selected_clip": session.sequence.selected_clip }))
}

fn tool_add_transform_key(session: &mut Session, arguments: &Value) -> Result<Value, String> {
    let clip_id = arg_u64(arguments, "clip_id")?;
    let key = TransformKey {
        time_s: arg_f32(arguments, "time_s", None)?,
        position_mm: arg_vec3(arguments, "position_mm")?,
        yaw_deg: arg_f32(arguments, "yaw_deg", Some(0.0))?,
        scale: arg_f32(arguments, "scale", Some(1.0))?,
        interp: parse_interp(arguments.get("interp"))?,
        ..Default::default()
    };
    if !session.sequence.upsert_transform_key(clip_id, key) {
        return Err(format!(
            "clip {clip_id} is not a transform clip or the key is invalid"
        ));
    }
    session.dirty = true;
    Ok(json!({ "clip": clip_summary(&session.sequence, clip_id) }))
}

fn tool_add_camera_key(session: &mut Session, arguments: &Value) -> Result<Value, String> {
    let clip_id = arg_u64(arguments, "clip_id")?;
    let key = CameraKey {
        time_s: arg_f32(arguments, "time_s", None)?,
        camera: ViewportCamera {
            target_mm: arg_vec3(arguments, "target_mm")?,
            yaw_deg: arg_f32(arguments, "yaw_deg", Some(0.0))?,
            pitch_deg: arg_f32(arguments, "pitch_deg", Some(0.0))?,
            distance_mm: arg_f32(arguments, "distance_mm", Some(5200.0))?,
        },
        interp: parse_interp(arguments.get("interp"))?,
        ..Default::default()
    };
    if !session.sequence.upsert_camera_key(clip_id, key) {
        return Err(format!("clip {clip_id} is not a camera clip"));
    }
    session.dirty = true;
    Ok(json!({ "clip": clip_summary(&session.sequence, clip_id) }))
}

fn tool_set_key_interp(session: &mut Session, arguments: &Value) -> Result<Value, String> {
    let clip_id = arg_u64(arguments, "clip_id")?;
    let key_index = arg_usize(arguments, "key_index")?;
    let interp = parse_interp(arguments.get("interp"))?;
    if !session.sequence.set_key_interp(clip_id, key_index, interp) {
        return Err(format!("no keyframe {key_index} in clip {clip_id}"));
    }
    session.dirty = true;
    Ok(json!({ "clip_id": clip_id, "key_index": key_index, "interp": interp }))
}

fn tool_set_fade_curve(session: &mut Session, arguments: &Value) -> Result<Value, String> {
    let clip_id = arg_u64(arguments, "clip_id")?;
    let curve = parse_curve(arguments.get("curve"), "curve")?;
    if !session.sequence.set_clip_fade_curve(clip_id, curve) {
        return Err(format!("unknown clip {clip_id}"));
    }
    session.dirty = true;
    Ok(json!({ "clip_id": clip_id, "fade_curve": curve }))
}

fn tool_move_clip(session: &mut Session, arguments: &Value) -> Result<Value, String> {
    let clip_id = arg_u64(arguments, "clip_id")?;
    if session.sequence.find_clip(clip_id).is_none() {
        return Err(format!("unknown clip {clip_id}"));
    }
    session
        .sequence
        .move_clip(clip_id, arg_f32(arguments, "start_s", None)?);
    session.dirty = true;
    Ok(json!({ "clip": clip_summary(&session.sequence, clip_id) }))
}

fn tool_trim_clip(session: &mut Session, arguments: &Value) -> Result<Value, String> {
    let clip_id = arg_u64(arguments, "clip_id")?;
    if session.sequence.find_clip(clip_id).is_none() {
        return Err(format!("unknown clip {clip_id}"));
    }
    session
        .sequence
        .trim_clip_end(clip_id, arg_f32(arguments, "end_s", None)?);
    session.dirty = true;
    Ok(json!({ "clip": clip_summary(&session.sequence, clip_id) }))
}

fn tool_ripple_trim(session: &mut Session, arguments: &Value) -> Result<Value, String> {
    let clip_id = arg_u64(arguments, "clip_id")?;
    if session.sequence.find_clip(clip_id).is_none() {
        return Err(format!("unknown clip {clip_id}"));
    }
    let end_s = arg_f32(arguments, "end_s", None)?;
    let all_tracks = arguments
        .get("all_tracks")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let applied = if all_tracks {
        session.sequence.ripple_trim_clip_all_tracks(clip_id, end_s)
    } else {
        session.sequence.ripple_trim_clip_end(clip_id, end_s)
    };
    session.dirty = true;
    Ok(json!({
        "applied_delta_s": applied,
        "all_tracks": all_tracks,
        "clip": clip_summary(&session.sequence, clip_id),
        "state": timeline_state(session),
    }))
}

fn tool_ripple_delete(session: &mut Session, arguments: &Value) -> Result<Value, String> {
    let clip_id = arg_u64(arguments, "clip_id")?;
    let clip = clip_summary(&session.sequence, clip_id);
    if clip.is_null() {
        return Err(format!("unknown clip {clip_id}"));
    }
    if !session.sequence.ripple_delete_clip(clip_id) {
        return Err(format!("failed to ripple delete clip {clip_id}"));
    }
    session.dirty = true;
    Ok(json!({
        "deleted": clip_id,
        "deleted_clip": clip,
        "state": timeline_state(session),
    }))
}

fn tool_slide_clip(session: &mut Session, arguments: &Value) -> Result<Value, String> {
    let clip_id = arg_u64(arguments, "clip_id")?;
    if session.sequence.find_clip(clip_id).is_none() {
        return Err(format!("unknown clip {clip_id}"));
    }
    let delta_s = arg_f32(arguments, "delta_s", None)?;
    let applied = session.sequence.slide_clip(clip_id, delta_s);
    if applied == 0.0 && delta_s.abs() > 1.0e-6 {
        return Err("clip needs both abutting neighbours or the delta is fully clamped".to_owned());
    }
    session.dirty = true;
    Ok(json!({
        "applied_delta_s": applied,
        "clip": clip_summary(&session.sequence, clip_id),
        "state": timeline_state(session),
    }))
}

fn tool_add_audio_clip(session: &mut Session, arguments: &Value) -> Result<Value, String> {
    let clip_name = arg(arguments, "clip_name")?
        .as_str()
        .ok_or_else(|| "argument \"clip_name\" must be a string".to_owned())?;
    let source_duration_s = arg_f32(arguments, "source_duration_s", None)?;
    let start_s = arg_f32(arguments, "start_s", Some(session.sequence.playhead_s))?;
    let clip_id = session
        .sequence
        .add_audio_clip(clip_name, source_duration_s, start_s)
        .ok_or_else(|| "invalid audio clip arguments".to_owned())?;
    session.dirty = true;
    Ok(json!({
        "new_clip_id": clip_id,
        "clip": clip_summary(&session.sequence, clip_id),
    }))
}

fn tool_add_video_clip(session: &mut Session, arguments: &Value) -> Result<Value, String> {
    let clip_name = arg(arguments, "clip_name")?
        .as_str()
        .ok_or_else(|| "argument \"clip_name\" must be a string".to_owned())?;
    let source_duration_s = arg_f32(arguments, "source_duration_s", None)?;
    let start_s = arg_f32(arguments, "start_s", Some(session.sequence.playhead_s))?;
    let clip_id = session
        .sequence
        .add_video_clip(clip_name, source_duration_s, start_s)
        .ok_or_else(|| "invalid video clip arguments or track limit reached".to_owned())?;
    session.dirty = true;
    Ok(json!({
        "new_clip_id": clip_id,
        "clip": clip_summary(&session.sequence, clip_id),
    }))
}

fn tool_apply_curve_template(session: &mut Session, arguments: &Value) -> Result<Value, String> {
    let clip_id = arg_u64(arguments, "clip_id")?;
    let channel = arg_usize(arguments, "channel")?;
    let template = parse_template(arguments.get("template"))?;
    let key_indices: Vec<usize> = match arguments.get("key_indices") {
        Some(value) => value
            .as_array()
            .ok_or_else(|| "argument \"key_indices\" must be an array".to_owned())?
            .iter()
            .map(|entry| {
                entry
                    .as_u64()
                    .map(|index| index as usize)
                    .ok_or_else(|| "key_indices must contain non-negative integers".to_owned())
            })
            .collect::<Result<Vec<_>, _>>()?,
        None => Vec::new(),
    };
    let applied = session
        .sequence
        .apply_curve_template(clip_id, channel, &key_indices, template);
    if applied == 0 {
        return Err(format!(
            "clip {clip_id} has no transform/camera channel {channel} keys to template"
        ));
    }
    session.dirty = true;
    Ok(json!({
        "clip_id": clip_id,
        "channel": channel,
        "template": template,
        "keys_targeted": applied,
        "state": timeline_state(session),
    }))
}

fn tool_roll_cut(session: &mut Session, arguments: &Value) -> Result<Value, String> {
    let left_id = arg_u64(arguments, "left_id")?;
    let right_id = arg_u64(arguments, "right_id")?;
    let delta_s = arg_f32(arguments, "delta_s", None)?;
    let applied = session.sequence.roll_cut(left_id, right_id, delta_s);
    if applied == 0.0 && delta_s.abs() > 1.0e-6 {
        return Err("clips are not adjacent/abutting or the delta is fully clamped".to_owned());
    }
    session.dirty = true;
    Ok(json!({
        "applied_delta_s": applied,
        "left": clip_summary(&session.sequence, left_id),
        "right": clip_summary(&session.sequence, right_id),
    }))
}

fn tool_slip_clip(session: &mut Session, arguments: &Value) -> Result<Value, String> {
    let clip_id = arg_u64(arguments, "clip_id")?;
    if session.sequence.find_clip(clip_id).is_none() {
        return Err(format!("unknown clip {clip_id}"));
    }
    let delta_s = arg_f32(arguments, "delta_s", None)?;
    let applied = session.sequence.slip_clip(clip_id, delta_s);
    session.dirty = true;
    Ok(json!({
        "applied_delta_s": applied,
        "source_in_s": session.sequence.clip_source_in(clip_id),
        "clip": clip_summary(&session.sequence, clip_id),
    }))
}

fn tool_split(session: &mut Session, arguments: &Value) -> Result<Value, String> {
    let clip_id = arg_u64(arguments, "clip_id")?;
    if let Some(time_s) = arguments.get("time_s").and_then(Value::as_f64) {
        session.sequence.seek(time_s as f32);
    }
    session.sequence.select_clip(Some(clip_id));
    if !session.sequence.split_selected_clip_at_playhead() {
        return Err(
            "playhead must be inside the clip with at least 0.1 s on both sides".to_owned(),
        );
    }
    session.dirty = true;
    Ok(json!({
        "selected_clip": session.sequence.selected_clip,
        "left": clip_summary(&session.sequence, clip_id),
        "right": clip_summary(
            &session.sequence,
            session.sequence.selected_clip.unwrap_or(clip_id)
        ),
    }))
}

fn tool_duplicate(session: &mut Session, arguments: &Value) -> Result<Value, String> {
    let clip_id = arg_u64(arguments, "clip_id")?;
    if session.sequence.find_clip(clip_id).is_none() {
        return Err(format!("unknown clip {clip_id}"));
    }
    session.sequence.select_clip(Some(clip_id));
    if !session.sequence.duplicate_selected_clip() {
        return Err(format!("failed to duplicate clip {clip_id}"));
    }
    let new_id = session.sequence.selected_clip;
    session.dirty = true;
    Ok(json!({
        "new_clip_id": new_id,
        "clip": new_id.map(|id| clip_summary(&session.sequence, id)),
    }))
}

fn tool_delete_clip(session: &mut Session, arguments: &Value) -> Result<Value, String> {
    let clip_id = arg_u64(arguments, "clip_id")?;
    if session.sequence.find_clip(clip_id).is_none() {
        return Err(format!("unknown clip {clip_id}"));
    }
    session.sequence.select_clip(Some(clip_id));
    if !session.sequence.delete_selected_clip() {
        return Err(format!("failed to delete clip {clip_id}"));
    }
    session.dirty = true;
    Ok(json!({ "deleted": clip_id }))
}

type ToolHandler = fn(&mut Session, &Value) -> Result<Value, String>;

struct ToolSpec {
    name: &'static str,
    description: &'static str,
    input_schema: Value,
    handler: ToolHandler,
}

fn object_schema(properties: Value, required: &[&str]) -> Value {
    json!({
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false,
    })
}

fn tools() -> Vec<ToolSpec> {
    let num = || json!({ "type": "number" });
    let int = || json!({ "type": "integer", "minimum": 0 });
    let vec3 =
        || json!({ "type": "array", "items": { "type": "number" }, "minItems": 3, "maxItems": 3 });
    vec![
        ToolSpec {
            name: "timeline.state",
            description: "Return the current animation sequence summary (tracks, clips, fade curves, source offsets, playhead).",
            input_schema: object_schema(json!({}), &[]),
            handler: tool_state,
        },
        ToolSpec {
            name: "timeline.sample",
            description: "Sample the sequence at the current playhead or at an optional time_s (skeleton, dual-clip blend, transforms, camera).",
            input_schema: object_schema(json!({ "time_s": num() }), &[]),
            handler: tool_sample,
        },
        ToolSpec {
            name: "timeline.load",
            description: "Load and strictly validate a trit-animation 1 JSON file (defaults to the session timeline path).",
            input_schema: object_schema(json!({ "path": { "type": "string" } }), &[]),
            handler: tool_load,
        },
        ToolSpec {
            name: "timeline.save",
            description: "Atomically save the current sequence as trit-animation 1 JSON.",
            input_schema: object_schema(json!({ "path": { "type": "string" } }), &[]),
            handler: tool_save,
        },
        ToolSpec {
            name: "timeline.reset_default",
            description: "Replace the in-memory sequence with the default demo timeline (not saved until timeline.save).",
            input_schema: object_schema(json!({}), &[]),
            handler: tool_reset,
        },
        ToolSpec {
            name: "timeline.set_playhead",
            description: "Scrub the playhead to time_s seconds (pauses playback).",
            input_schema: object_schema(json!({ "time_s": num() }), &["time_s"]),
            handler: tool_set_playhead,
        },
        ToolSpec {
            name: "timeline.select_clip",
            description: "Select a clip by id, or pass null to clear the selection.",
            input_schema: object_schema(
                json!({ "clip_id": { "type": ["integer", "null"] } }),
                &["clip_id"],
            ),
            handler: tool_select_clip,
        },
        ToolSpec {
            name: "timeline.add_transform_key",
            description: "Insert or update (within 0.02 s) a transform keyframe on a transform clip. interp: linear|stepped|ease|bezier.",
            input_schema: object_schema(
                json!({
                    "clip_id": int(), "time_s": num(), "position_mm": vec3(),
                    "yaw_deg": num(), "scale": num(),
                    "interp": { "type": "string", "enum": ["linear", "stepped", "ease", "bezier", "auto_clamped"] },
                }),
                &["clip_id", "time_s", "position_mm"],
            ),
            handler: tool_add_transform_key,
        },
        ToolSpec {
            name: "timeline.add_camera_key",
            description: "Insert or update a camera keyframe on a camera clip. interp: linear|stepped|ease|bezier.",
            input_schema: object_schema(
                json!({
                    "clip_id": int(), "time_s": num(), "target_mm": vec3(),
                    "yaw_deg": num(), "pitch_deg": num(), "distance_mm": num(),
                    "interp": { "type": "string", "enum": ["linear", "stepped", "ease", "bezier", "auto_clamped"] },
                }),
                &["clip_id", "time_s", "target_mm"],
            ),
            handler: tool_add_camera_key,
        },
        ToolSpec {
            name: "timeline.set_key_interp",
            description: "Set interpolation mode of one keyframe: linear|stepped|ease|bezier.",
            input_schema: object_schema(
                json!({
                    "clip_id": int(), "key_index": int(),
                    "interp": { "type": "string", "enum": ["linear", "stepped", "ease", "bezier", "auto_clamped"] },
                }),
                &["clip_id", "key_index", "interp"],
            ),
            handler: tool_set_key_interp,
        },
        ToolSpec {
            name: "timeline.set_fade_curve",
            description: "Set the crossfade curve of an incoming clip: linear|smooth|ease_in|ease_out.",
            input_schema: object_schema(
                json!({
                    "clip_id": int(),
                    "curve": { "type": "string", "enum": ["linear", "smooth", "ease_in", "ease_out"] },
                }),
                &["clip_id", "curve"],
            ),
            handler: tool_set_fade_curve,
        },
        ToolSpec {
            name: "timeline.move_clip",
            description: "Move a clip to start_s (0.05 s snapping, clamped to the timeline).",
            input_schema: object_schema(
                json!({ "clip_id": int(), "start_s": num() }),
                &["clip_id", "start_s"],
            ),
            handler: tool_move_clip,
        },
        ToolSpec {
            name: "timeline.trim_clip",
            description: "Trim a clip's right edge to end_s (keyframe clips drop keys past the edge and keep a boundary key).",
            input_schema: object_schema(
                json!({ "clip_id": int(), "end_s": num() }),
                &["clip_id", "end_s"],
            ),
            handler: tool_trim_clip,
        },
        ToolSpec {
            name: "timeline.ripple_trim",
            description: "Ripple-trim a clip's right edge to end_s and shift later clips by the applied delta. all_tracks=true also shifts clips on other tracks that start at/after the old end.",
            input_schema: object_schema(
                json!({
                    "clip_id": int(), "end_s": num(),
                    "all_tracks": { "type": "boolean" },
                }),
                &["clip_id", "end_s"],
            ),
            handler: tool_ripple_trim,
        },
        ToolSpec {
            name: "timeline.roll_cut",
            description: "Roll the shared cut between two abutting clips by delta_s, re-basing the right clip's content.",
            input_schema: object_schema(
                json!({ "left_id": int(), "right_id": int(), "delta_s": num() }),
                &["left_id", "right_id", "delta_s"],
            ),
            handler: tool_roll_cut,
        },
        ToolSpec {
            name: "timeline.slip_clip",
            description: "Slip a clip's source content by delta_s without changing its timeline start or duration.",
            input_schema: object_schema(
                json!({ "clip_id": int(), "delta_s": num() }),
                &["clip_id", "delta_s"],
            ),
            handler: tool_slip_clip,
        },
        ToolSpec {
            name: "timeline.split_at_playhead",
            description: "Split a clip at the playhead (or optional time_s); the right half becomes selected.",
            input_schema: object_schema(json!({ "clip_id": int(), "time_s": num() }), &["clip_id"]),
            handler: tool_split,
        },
        ToolSpec {
            name: "timeline.duplicate_clip",
            description: "Duplicate a clip and return the new clip id.",
            input_schema: object_schema(json!({ "clip_id": int() }), &["clip_id"]),
            handler: tool_duplicate,
        },
        ToolSpec {
            name: "timeline.delete_clip",
            description: "Delete a clip by id.",
            input_schema: object_schema(json!({ "clip_id": int() }), &["clip_id"]),
            handler: tool_delete_clip,
        },
        ToolSpec {
            name: "timeline.ripple_delete_clip",
            description: "Ripple-delete a clip: remove it and shift later clips (same track and other tracks starting at/after its end) left by its duration.",
            input_schema: object_schema(json!({ "clip_id": int() }), &["clip_id"]),
            handler: tool_ripple_delete,
        },
        ToolSpec {
            name: "timeline.slide_clip",
            description: "Slide a clip by delta_s while abutting neighbours absorb the move (previous grows/shrinks, next edge moves with the clip).",
            input_schema: object_schema(
                json!({ "clip_id": int(), "delta_s": num() }),
                &["clip_id", "delta_s"],
            ),
            handler: tool_slide_clip,
        },
        ToolSpec {
            name: "timeline.add_audio_clip",
            description: "Add an audio waveform clip (for example sentinel_hum/win/collect/lose/pulse) to the audio track, snapped to 0.05 s.",
            input_schema: object_schema(
                json!({
                    "clip_name": { "type": "string" },
                    "source_duration_s": num(),
                    "start_s": num(),
                }),
                &["clip_name", "source_duration_s"],
            ),
            handler: tool_add_audio_clip,
        },
        ToolSpec {
            name: "timeline.add_video_clip",
            description: "Add a video clip (clip_name references a decoded editor video library asset such as sentinel_scan) to the video track, snapped to 0.05 s.",
            input_schema: object_schema(
                json!({
                    "clip_name": { "type": "string" },
                    "source_duration_s": num(),
                    "start_s": num(),
                }),
                &["clip_name", "source_duration_s"],
            ),
            handler: tool_add_video_clip,
        },
        ToolSpec {
            name: "timeline.apply_curve_template",
            description: "Apply a curve template (linear|smooth|ease_out|bounce|stepped|auto_clamped) to one channel of a transform/camera clip; optional key_indices selects keys, otherwise all keys.",
            input_schema: object_schema(
                json!({
                    "clip_id": int(), "channel": int(),
                    "template": { "type": "string", "enum": ["linear", "smooth", "ease_out", "bounce", "stepped", "auto_clamped"] },
                    "key_indices": { "type": "array", "items": int() },
                }),
                &["clip_id", "channel", "template"],
            ),
            handler: tool_apply_curve_template,
        },
    ]
}

fn call_tool(session: &mut Session, name: &str, arguments: &Value) -> Result<Value, String> {
    let tools = tools();
    let spec = tools
        .iter()
        .find(|tool| tool.name == name)
        .ok_or_else(|| format!("unknown tool {name:?}"))?;
    (spec.handler)(session, arguments)
}

fn mcp_tools_json() -> Value {
    Value::Array(
        tools()
            .into_iter()
            .map(|tool| {
                json!({
                    "name": tool.name,
                    "description": tool.description,
                    "inputSchema": tool.input_schema,
                })
            })
            .collect(),
    )
}

fn handle_request(session: &mut Session, request: &Value) -> Option<Value> {
    let id = request.get("id").cloned();
    let method = request.get("method").and_then(Value::as_str).unwrap_or("");
    let params = request.get("params").cloned().unwrap_or(Value::Null);
    if id.is_none() && (method.starts_with("notifications/") || method == "initialized") {
        return None;
    }
    let response = match method {
        "initialize" => {
            let version = params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or(PROTOCOL_VERSION);
            json!({
                "protocolVersion": version,
                "capabilities": { "tools": { "listChanged": false } },
                "serverInfo": { "name": "trit-gui", "version": env!("CARGO_PKG_VERSION") },
            })
        }
        "ping" => json!({}),
        "tools/list" => json!({ "tools": mcp_tools_json() }),
        "tools/call" => {
            let name = params.get("name").and_then(Value::as_str).unwrap_or("");
            let arguments = params
                .get("arguments")
                .cloned()
                .unwrap_or_else(|| json!({}));
            match call_tool(session, name, &arguments) {
                Ok(result) => json!({
                    "content": [{ "type": "text", "text": result.to_string() }],
                    "isError": false,
                }),
                Err(error) => json!({
                    "content": [{ "type": "text", "text": error }],
                    "isError": true,
                }),
            }
        }
        "resources/list" => json!({ "resources": [] }),
        "prompts/list" => json!({ "prompts": [] }),
        other => {
            return Some(json!({
                "jsonrpc": "2.0",
                "id": id.unwrap_or(Value::Null),
                "error": { "code": -32601, "message": format!("method not found: {other}") },
            }));
        }
    };
    Some(json!({ "jsonrpc": "2.0", "id": id.unwrap_or(Value::Null), "result": response }))
}

struct ParsedArgs {
    mode: String,
    tool: Option<String>,
    raw_args: Option<String>,
    root: Option<PathBuf>,
}

fn parse_args(argv: &[String]) -> Result<ParsedArgs, String> {
    let mut positional = Vec::new();
    let mut root: Option<PathBuf> = None;
    let mut index = 0;
    while index < argv.len() {
        let item = &argv[index];
        if item == "--root" {
            let Some(value) = argv.get(index + 1) else {
                return Err("--root requires a directory".to_owned());
            };
            root = Some(PathBuf::from(value));
            index += 2;
            continue;
        }
        positional.push(item.clone());
        index += 1;
    }
    let Some(mode) = positional.first().cloned() else {
        return Err("usage: trit-gui <mcp|call <tool> [json-args]> [--root <dir>]".to_owned());
    };
    Ok(ParsedArgs {
        mode,
        tool: positional.get(1).cloned(),
        raw_args: positional.get(2).cloned(),
        root,
    })
}

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    if argv.iter().any(|arg| arg == "-h" || arg == "--help") {
        println!(
            "trit-gui {} — TRIT editor AI bridge\n\nUSAGE:\n  trit-gui mcp [--root <dir>]\n  trit-gui call <tool> [json-args] [--root <dir>]\n  trit-gui tools [--root <dir>]\n",
            env!("CARGO_PKG_VERSION")
        );
        return;
    }
    let ParsedArgs {
        mode,
        tool,
        raw_args,
        root,
    } = match parse_args(&argv) {
        Ok(parsed) => parsed,
        Err(error) => {
            eprintln!("trit-gui: {error}");
            std::process::exit(2);
        }
    };
    let root =
        root.unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
    let mut session = Session::open(root);
    match mode.as_str() {
        "mcp" => {
            let stdin = std::io::stdin();
            let stdout = std::io::stdout();
            let mut out = stdout.lock();
            for line in stdin.lock().lines() {
                let Ok(line) = line else {
                    break;
                };
                let line = line.trim();
                if line.is_empty() {
                    continue;
                }
                let request: Value = match serde_json::from_str(line) {
                    Ok(value) => value,
                    Err(error) => {
                        let response = json!({
                            "jsonrpc": "2.0",
                            "id": null,
                            "error": { "code": -32700, "message": format!("parse error: {error}") },
                        });
                        let _ = writeln!(out, "{response}");
                        let _ = out.flush();
                        continue;
                    }
                };
                if let Some(response) = handle_request(&mut session, &request) {
                    let _ = writeln!(out, "{response}");
                    let _ = out.flush();
                }
            }
        }
        "tools" => {
            println!("{}", mcp_tools_json());
        }
        "call" => {
            let Some(tool) = tool else {
                eprintln!("trit-gui: call requires a tool name");
                std::process::exit(2);
            };
            let arguments: Value = match raw_args {
                Some(raw) => match serde_json::from_str(&raw) {
                    Ok(value) => value,
                    Err(error) => {
                        eprintln!("trit-gui: invalid JSON args: {error}");
                        std::process::exit(2);
                    }
                },
                None => json!({}),
            };
            match call_tool(&mut session, &tool, &arguments) {
                Ok(result) => println!("{result}"),
                Err(error) => {
                    eprintln!("trit-gui: {error}");
                    std::process::exit(1);
                }
            }
        }
        other => {
            eprintln!("trit-gui: unknown mode {other:?}");
            std::process::exit(2);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("trit-gui-test-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn mcp_initialize_list_and_timeline_tools_roundtrip() {
        let root = temp_root("roundtrip");
        let mut session = Session::open(root.clone());
        let init = handle_request(
            &mut session,
            &json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": { "protocolVersion": "2024-11-05" } }),
        )
        .unwrap();
        assert_eq!(init["result"]["protocolVersion"], "2024-11-05");
        assert_eq!(init["result"]["serverInfo"]["name"], "trit-gui");
        assert!(
            handle_request(
                &mut session,
                &json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })
            )
            .is_none()
        );

        let list = handle_request(
            &mut session,
            &json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
        )
        .unwrap();
        let tools = list["result"]["tools"].as_array().unwrap();
        assert!(tools.len() >= 15);
        assert!(
            tools
                .iter()
                .any(|tool| tool["name"] == "timeline.ripple_trim")
        );
        assert!(
            tools
                .iter()
                .any(|tool| tool["name"] == "timeline.set_fade_curve")
        );

        let call = |session: &mut Session, name: &str, arguments: Value| -> Value {
            let response = handle_request(
                session,
                &json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": { "name": name, "arguments": arguments } }),
            )
            .unwrap();
            assert_eq!(response["result"]["isError"], false, "{response}");
            let text = response["result"]["content"][0]["text"].as_str().unwrap();
            serde_json::from_str(text).unwrap()
        };

        let state = call(&mut session, "timeline.state", json!({}));
        let tracks = state["tracks"].as_array().unwrap();
        assert_eq!(tracks.len(), 3);
        let skeleton_track = &tracks[0];
        let clip0 = skeleton_track["clips"][0]["id"].as_u64().unwrap();
        let clip1 = skeleton_track["clips"][1]["id"].as_u64().unwrap();
        let transform_track = tracks
            .iter()
            .find(|track| track["kind"] == "transform")
            .unwrap();
        let transform_clip = transform_track["clips"][0]["id"].as_u64().unwrap();

        // Add a keyframe and switch its interpolation.
        let keyed = call(
            &mut session,
            "timeline.add_transform_key",
            json!({
                "clip_id": transform_clip, "time_s": 2.0,
                "position_mm": [120.0, 1700.0, -6700.0], "yaw_deg": 15.0, "scale": 1.6,
                "interp": "ease"
            }),
        );
        assert_eq!(keyed["clip"]["kind"]["key_count"], 6);
        call(
            &mut session,
            "timeline.set_key_interp",
            json!({ "clip_id": transform_clip, "key_index": 2, "interp": "bezier" }),
        );

        // Ripple, roll and slip through the bridge.
        let rippled = call(
            &mut session,
            "timeline.ripple_trim",
            json!({ "clip_id": clip0, "end_s": 1.0 }),
        );
        assert!((rippled["applied_delta_s"].as_f64().unwrap() + 0.8).abs() < 1e-3);
        let starts: Vec<f64> = rippled["state"]["tracks"][0]["clips"]
            .as_array()
            .unwrap()
            .iter()
            .map(|clip| clip["start_s"].as_f64().unwrap())
            .collect();
        assert!((starts[1] - 1.4).abs() < 1e-3 && (starts[2] - 3.6).abs() < 1e-3);

        call(
            &mut session,
            "timeline.move_clip",
            json!({ "clip_id": clip1, "start_s": 1.0 }),
        );
        let rolled = call(
            &mut session,
            "timeline.roll_cut",
            json!({ "left_id": clip0, "right_id": clip1, "delta_s": 0.3 }),
        );
        assert!((rolled["applied_delta_s"].as_f64().unwrap() - 0.3).abs() < 1e-3);
        assert!((rolled["right"]["kind"]["source_in_s"].as_f64().unwrap() - 0.3).abs() < 1e-3);
        let slipped = call(
            &mut session,
            "timeline.slip_clip",
            json!({ "clip_id": clip1, "delta_s": 0.5 }),
        );
        assert!((slipped["source_in_s"].as_f64().unwrap() - 1.8).abs() < 1e-3);

        // Duplicate a skeleton clip to create a crossfade and set its curve.
        let dup = call(
            &mut session,
            "timeline.duplicate_clip",
            json!({ "clip_id": clip1 }),
        );
        let copy_id = dup["new_clip_id"].as_u64().unwrap();
        call(
            &mut session,
            "timeline.set_fade_curve",
            json!({ "clip_id": copy_id, "curve": "smooth" }),
        );
        call(
            &mut session,
            "timeline.set_playhead",
            json!({ "time_s": 3.95 }),
        );
        let sample = call(&mut session, "timeline.sample", json!({}));
        assert!(
            sample["skeleton_blend"].is_object(),
            "expected dual clip blend: {sample}"
        );

        // Save -> load roundtrip and error reporting for bad arguments.
        let saved = call(&mut session, "timeline.save", json!({}));
        assert_eq!(saved["saved"], true);
        let loaded = call(&mut session, "timeline.load", json!({}));
        assert_eq!(loaded["loaded"], true);
        let error = handle_request(
            &mut session,
            &json!({ "jsonrpc": "2.0", "id": 9, "method": "tools/call", "params": { "name": "timeline.trim_clip", "arguments": { "clip_id": 9999, "end_s": 1.0 } } }),
        )
        .unwrap();
        assert_eq!(error["result"]["isError"], true);
        let _ = std::fs::remove_dir_all(&root);
    }

    fn state_clips_of<'a>(state: &'a Value, kind: &str) -> Vec<&'a Value> {
        state["tracks"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|track| track["clips"].as_array().unwrap().iter())
            .filter(|clip| clip["kind"]["type"] == kind)
            .collect()
    }

    fn state_clip(state: &Value, id: u64) -> &Value {
        state["tracks"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|track| track["clips"].as_array().unwrap().iter())
            .find(|clip| clip["id"].as_u64() == Some(id))
            .unwrap_or_else(|| panic!("clip {id} missing from state"))
    }

    #[test]
    fn mcp_new_timeline_tools_cover_audio_templates_ripple_delete_slide_and_auto_clamp() {
        let root = temp_root("newtools");
        let mut session = Session::open(root.clone());
        let call = |session: &mut Session, name: &str, arguments: Value| -> Value {
            let response = handle_request(
                session,
                &json!({ "jsonrpc": "2.0", "id": 3, "method": "tools/call", "params": { "name": name, "arguments": arguments } }),
            )
            .unwrap();
            assert_eq!(response["result"]["isError"], false, "{response}");
            let text = response["result"]["content"][0]["text"].as_str().unwrap();
            serde_json::from_str(text).unwrap()
        };
        let state = call(&mut session, "timeline.state", json!({}));
        let skeleton_ids: Vec<u64> = state_clips_of(&state, "skeleton")
            .iter()
            .map(|clip| clip["id"].as_u64().unwrap())
            .collect();
        assert_eq!(skeleton_ids.len(), 3);
        let transform_id = state_clips_of(&state, "transform")[0]["id"]
            .as_u64()
            .unwrap();

        let added = call(
            &mut session,
            "timeline.add_audio_clip",
            json!({ "clip_name": "sentinel_hum", "source_duration_s": 1.0, "start_s": 0.25 }),
        );
        let audio_id = added["new_clip_id"].as_u64().unwrap();
        assert_eq!(added["clip"]["kind"]["type"], "audio");
        assert!((added["clip"]["start_s"].as_f64().unwrap() - 0.25).abs() < 1e-3);
        let state = call(&mut session, "timeline.state", json!({}));
        assert_eq!(state_clips_of(&state, "audio").len(), 1);
        let video = call(
            &mut session,
            "timeline.add_video_clip",
            json!({ "clip_name": "sentinel_scan", "source_duration_s": 2.0, "start_s": 1.5 }),
        );
        assert_eq!(video["clip"]["kind"]["type"], "video");
        assert_eq!(video["clip"]["kind"]["clip_name"], "sentinel_scan");
        assert!((video["clip"]["start_s"].as_f64().unwrap() - 1.5).abs() < 1e-3);
        assert_eq!(
            call(&mut session, "timeline.state", json!({}))["tracks"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|track| track["kind"] == "video")
                .count(),
            1
        );

        let tpl = call(
            &mut session,
            "timeline.apply_curve_template",
            json!({ "clip_id": transform_id, "channel": 1, "template": "bounce" }),
        );
        assert_eq!(tpl["keys_targeted"], 5);
        assert_eq!(tpl["template"], "bounce");
        let interp = call(
            &mut session,
            "timeline.set_key_interp",
            json!({ "clip_id": transform_id, "key_index": 1, "interp": "auto_clamped" }),
        );
        assert_eq!(interp["interp"], "auto_clamped");

        let before = call(&mut session, "timeline.state", json!({}));
        let clip1_start_before = state_clip(&before, skeleton_ids[1])["start_s"]
            .as_f64()
            .unwrap();
        let ripple = call(
            &mut session,
            "timeline.ripple_trim",
            json!({ "clip_id": skeleton_ids[0], "end_s": 1.5, "all_tracks": true }),
        );
        assert_eq!(ripple["all_tracks"], true);
        assert!(
            (ripple["applied_delta_s"].as_f64().unwrap() + 0.3).abs() < 0.01,
            "{ripple}"
        );
        let state = call(&mut session, "timeline.state", json!({}));
        let clip1_start_after = state_clip(&state, skeleton_ids[1])["start_s"]
            .as_f64()
            .unwrap();
        assert!(
            (clip1_start_after - (clip1_start_before - 0.3)).abs() < 0.02,
            "before={clip1_start_before} after={clip1_start_after}"
        );

        call(
            &mut session,
            "timeline.move_clip",
            json!({ "clip_id": skeleton_ids[1], "start_s": 1.5 }),
        );
        call(
            &mut session,
            "timeline.move_clip",
            json!({ "clip_id": skeleton_ids[2], "start_s": 3.3 }),
        );
        let slide = call(
            &mut session,
            "timeline.slide_clip",
            json!({ "clip_id": skeleton_ids[1], "delta_s": 0.2 }),
        );
        assert!(
            (slide["applied_delta_s"].as_f64().unwrap() - 0.2).abs() < 1e-3,
            "{slide}"
        );
        assert!(
            (slide["clip"]["start_s"].as_f64().unwrap() - 1.7).abs() < 1e-3,
            "{slide}"
        );

        let deleted = call(
            &mut session,
            "timeline.ripple_delete_clip",
            json!({ "clip_id": audio_id }),
        );
        assert_eq!(deleted["deleted"], audio_id);
        assert!(state_clips_of(&deleted["state"], "audio").is_empty());

        // Sample reports pose arrays for crossfades.
        let mut probe = Session::open(root.clone());
        call(
            &mut probe,
            "timeline.move_clip",
            json!({ "clip_id": skeleton_ids[1], "start_s": 1.4 }),
        );
        let sample = call(&mut probe, "timeline.sample", json!({ "time_s": 1.6 }));
        assert_eq!(sample["skeleton_blend"]["pose_count"], 2, "{sample}");
        assert_eq!(
            sample["skeleton_blend"]["poses"].as_array().unwrap().len(),
            2
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
