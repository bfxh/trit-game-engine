//! Device-free slice audio: synthetic clips, spatial sentinel loops, one-shot
//! event triggers and per-frame PCM rendering on top of `trit-audio`.
//!
//! Nothing in this module opens an audio device: the caller receives a small
//! block rendered into an internal scratch buffer every frame and only sees
//! statistics (active voices, rendered frames, peak level).

use trit_audio::{AudioEvent, AudioListener, Clip, SceneAudio, SceneVoice, SpatialParams};
use trit_scene::{ComponentValue, EntityId, Scene};

use crate::slice::{AUDIO_LOOP_COMPONENT, SliceError};

/// Sample rate of the slice mixer.
pub const AUDIO_SAMPLE_RATE: u32 = 48_000;
/// Output channel count of the slice mixer (stereo).
pub const AUDIO_CHANNELS: u16 = 2;

/// Looping sentinel hum clip name.
pub const SENTINEL_HUM_CLIP: &str = "sentinel_hum";
/// Crystal pickup clip name.
pub const COLLECT_CLIP: &str = "collect";
/// Ambient pulse clip name.
pub const PULSE_CLIP: &str = "pulse";
/// Mission-complete clip name.
pub const WIN_CLIP: &str = "win";
/// Out-of-time clip name.
pub const LOSE_CLIP: &str = "lose";

/// Clips registered on every rebuilt [`SliceAudio`].
pub const SLICE_CLIPS: [&str; 5] = [
    COLLECT_CLIP,
    LOSE_CLIP,
    PULSE_CLIP,
    SENTINEL_HUM_CLIP,
    WIN_CLIP,
];

/// Audio statistics surfaced to the HUD and tests.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SliceAudioStats {
    /// Voices active at the last query.
    pub active_voices: usize,
    /// Total PCM output frames rendered.
    pub rendered_frames: u64,
    /// Samples clamped to `[-1, 1]` during rendering.
    pub clipped_samples: u64,
    /// One-shot and loop events posted since the last reset.
    pub events_posted: u64,
    /// Voices triggered by event flushes.
    pub events_flushed: u64,
    /// Events dropped because no clip was registered.
    pub dropped_missing_clip: u64,
    /// Events dropped because voice limits were full.
    pub dropped_limit: u64,
    /// Voices stolen by higher-priority events.
    pub stolen_voices: u64,
    /// Peak absolute sample of the most recent rendered block.
    pub last_peak: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LoopVoice {
    entity: Option<EntityId>,
    slot: usize,
    voice: trit_audio::VoiceId,
}

/// Synthetic clip bank + [`SceneAudio`] wrapper used by the slice loop.
pub struct SliceAudio {
    scene_audio: SceneAudio,
    scratch: Vec<f32>,
    loops: Vec<LoopVoice>,
    rendered_blocks: u64,
    rendered_frames: u64,
    clipped_samples: u64,
    events_posted: u64,
    events_flushed: u64,
    dropped_missing_clip: u64,
    dropped_limit: u64,
    stolen_voices: u64,
    last_peak: f32,
}

impl SliceAudio {
    /// Creates a slice audio mixer with the five synthetic clips registered
    /// and bounded voice limits.
    pub fn new() -> Result<Self, SliceError> {
        let scene_audio = build_scene_audio()?;
        Ok(Self {
            scene_audio,
            scratch: Vec::new(),
            loops: Vec::new(),
            rendered_blocks: 0,
            rendered_frames: 0,
            clipped_samples: 0,
            events_posted: 0,
            events_flushed: 0,
            dropped_missing_clip: 0,
            dropped_limit: 0,
            stolen_voices: 0,
            last_peak: 0.0,
        })
    }

    /// Active spatial/non-spatial voices in ascending voice id order.
    pub fn active_voices(&self) -> Vec<SceneVoice> {
        self.scene_audio.active_voices()
    }

    /// Number of active voices.
    pub fn active_voices_count(&self) -> usize {
        self.scene_audio.active_voice_count()
    }

    /// Current listener.
    pub fn listener(&self) -> &AudioListener {
        self.scene_audio.listener()
    }

    /// Statistics snapshot.
    pub fn stats(&self) -> SliceAudioStats {
        SliceAudioStats {
            active_voices: self.scene_audio.active_voice_count(),
            rendered_frames: self.rendered_frames,
            clipped_samples: self.clipped_samples,
            events_posted: self.events_posted,
            events_flushed: self.events_flushed,
            dropped_missing_clip: self.dropped_missing_clip,
            dropped_limit: self.dropped_limit,
            stolen_voices: self.stolen_voices,
            last_peak: self.last_peak,
        }
    }

    /// Number of rendered blocks since the last reset.
    pub fn rendered_blocks(&self) -> u64 {
        self.rendered_blocks
    }

    /// Whether the clip registry contains `name`.
    #[cfg(test)]
    fn has_clip(&self, name: &str) -> bool {
        self.scene_audio.clip_names().contains(&name)
    }

    /// Rebuilds the mixer, registers all clips and starts one looping spatial
    /// voice for every entity carrying `audio.loop` (in ascending entity id
    /// order). Existing voices, queues and counters are discarded.
    pub fn reset_loops(&mut self, scene: &Scene) -> Result<(), SliceError> {
        let mut entries: Vec<(Option<EntityId>, String, [i64; 3])> = Vec::new();
        for entity in scene.iter_entities() {
            let Some(clip) = entity
                .component(AUDIO_LOOP_COMPONENT)
                .and_then(ComponentValue::as_str)
            else {
                continue;
            };
            if !SLICE_CLIPS.contains(&clip) {
                continue;
            }
            let position = scene.world_transform(entity.id())?.translation;
            entries.push((Some(entity.id()), clip.to_owned(), position));
        }
        self.rebuild_loops(&entries)
    }

    /// Rebuilds the mixer with looping voices described by `(clip, position)`
    /// entries (for snapshots that do not contain a local `Scene`). The index
    /// of each entry is its slot for [`SliceAudio::advance_loop_positions`].
    pub fn reset_loop_entries(&mut self, entries: &[(String, [i64; 3])]) -> Result<(), SliceError> {
        let entries: Vec<(Option<EntityId>, String, [i64; 3])> = entries
            .iter()
            .filter(|(clip, _)| SLICE_CLIPS.contains(&clip.as_str()))
            .map(|(clip, position)| (None, clip.clone(), *position))
            .collect();
        self.rebuild_loops(&entries)
    }

    fn rebuild_loops(
        &mut self,
        loop_entities: &[(Option<EntityId>, String, [i64; 3])],
    ) -> Result<(), SliceError> {
        let mut fresh = build_scene_audio()?;
        let params = SpatialParams::new(800, 20_000)?;
        for (_, clip, position) in loop_entities {
            let event = AudioEvent::at(clip.as_str(), *position)?
                .with_spatial(params)
                .with_gain(0.55)
                .with_priority(100)
                .with_looping(true);
            fresh.post_event(event)?;
        }
        let report = fresh.flush_events()?;
        let loops: Vec<LoopVoice> = loop_entities
            .iter()
            .zip(report.triggered.iter().copied())
            .enumerate()
            .map(|(slot, ((entity, _, _), voice))| LoopVoice {
                entity: *entity,
                slot,
                voice,
            })
            .collect();
        let posted = loop_entities.len() as u64;
        *self = Self {
            scene_audio: fresh,
            scratch: Vec::new(),
            loops,
            rendered_blocks: 0,
            rendered_frames: 0,
            clipped_samples: 0,
            events_posted: posted,
            events_flushed: report.triggered.len() as u64,
            dropped_missing_clip: report.dropped_missing_clip as u64,
            dropped_limit: report.dropped_limit as u64,
            stolen_voices: report.stolen.len() as u64,
            last_peak: 0.0,
        };
        Ok(())
    }

    fn post(&mut self, event: AudioEvent) -> Result<(), SliceError> {
        self.scene_audio.post_event(event)?;
        self.events_posted = self.events_posted.saturating_add(1);
        Ok(())
    }

    /// Posts a spatial crystal-pickup event at `position_mm`.
    pub fn trigger_collect(&mut self, position_mm: [i64; 3]) -> Result<(), SliceError> {
        let spatial = SpatialParams::new(300, 14_000)?;
        let event = AudioEvent::at(COLLECT_CLIP, position_mm)?
            .with_spatial(spatial)
            .with_gain(0.9)
            .with_priority(20);
        self.post(event)
    }

    /// Posts the soft non-spatial ambient pulse event.
    pub fn trigger_pulse(&mut self) -> Result<(), SliceError> {
        let event = AudioEvent::new(PULSE_CLIP)?
            .with_gain(0.25)
            .with_priority(5);
        self.post(event)
    }

    /// Posts the mission-complete chord.
    pub fn trigger_win(&mut self) -> Result<(), SliceError> {
        let event = AudioEvent::new(WIN_CLIP)?.with_gain(0.85).with_priority(30);
        self.post(event)
    }

    /// Posts the out-of-time signal.
    pub fn trigger_lose(&mut self) -> Result<(), SliceError> {
        let event = AudioEvent::new(LOSE_CLIP)?
            .with_gain(0.85)
            .with_priority(30);
        self.post(event)
    }

    /// Updates the listener from the camera and yaw, moves every looping
    /// sentinel voice to its entity's current world position, flushes queued
    /// events and renders one PCM block (`frame_dt_ns` worth of frames,
    /// clamped to 32..=4096 frames) into the scratch buffer.
    ///
    /// The listener right vector is `[cos(yaw), 0, -sin(yaw)]`, matching the
    /// app's forward `[sin(yaw), 0, cos(yaw)]` convention.
    pub fn advance(
        &mut self,
        scene: &Scene,
        camera_mm: [i64; 3],
        yaw_deg: f32,
        frame_dt_ns: u64,
    ) -> Result<(), SliceError> {
        self.advance_inner(Some(scene), None, camera_mm, yaw_deg, frame_dt_ns)
    }

    /// Like [`SliceAudio::advance`], but takes loop voice positions by slot
    /// index instead of reading a local `Scene` (used for replicated
    /// snapshots).
    pub fn advance_loop_positions(
        &mut self,
        loop_positions: &[[i64; 3]],
        camera_mm: [i64; 3],
        yaw_deg: f32,
        frame_dt_ns: u64,
    ) -> Result<(), SliceError> {
        self.advance_inner(None, Some(loop_positions), camera_mm, yaw_deg, frame_dt_ns)
    }

    fn advance_inner(
        &mut self,
        scene: Option<&Scene>,
        loop_positions: Option<&[[i64; 3]]>,
        camera_mm: [i64; 3],
        yaw_deg: f32,
        frame_dt_ns: u64,
    ) -> Result<(), SliceError> {
        let yaw = f64::from(yaw_deg.to_radians());
        let (sin_yaw, cos_yaw) = yaw.sin_cos();
        let listener = AudioListener::new(camera_mm, [cos_yaw as f32, 0.0, -sin_yaw as f32])?;
        self.scene_audio.update_listener(listener)?;
        for loop_voice in &self.loops {
            let position = if let Some(scene) = scene {
                loop_voice
                    .entity
                    .and_then(|entity| scene.world_transform(entity).ok())
                    .map(|world| world.translation)
            } else {
                loop_positions.and_then(|positions| positions.get(loop_voice.slot).copied())
            };
            if let Some(position) = position {
                let _ = self.scene_audio.move_voice(loop_voice.voice, position);
            }
        }
        let report = self.scene_audio.flush_events()?;
        self.events_flushed = self
            .events_flushed
            .saturating_add(report.triggered.len() as u64);
        self.stolen_voices = self
            .stolen_voices
            .saturating_add(report.stolen.len() as u64);
        self.dropped_limit = self
            .dropped_limit
            .saturating_add(report.dropped_limit as u64);
        self.dropped_missing_clip = self
            .dropped_missing_clip
            .saturating_add(report.dropped_missing_clip as u64);
        let frames =
            ((u128::from(frame_dt_ns) * u128::from(AUDIO_SAMPLE_RATE)) / 1_000_000_000) as usize;
        let frames = frames.clamp(32, 4096);
        let samples = frames * usize::from(AUDIO_CHANNELS);
        self.scratch.resize(samples, 0.0);
        let stats = self.scene_audio.render(&mut self.scratch)?;
        self.rendered_blocks = self.rendered_blocks.saturating_add(1);
        self.rendered_frames = self.rendered_frames.saturating_add(stats.frames as u64);
        self.clipped_samples = self.clipped_samples.saturating_add(stats.clipped_samples);
        self.last_peak = self
            .scratch
            .iter()
            .fold(0.0f32, |peak, sample| peak.max(sample.abs()));
        Ok(())
    }
}

/// Number of envelope buckets returned by [`waveform_peaks`].
pub const WAVEFORM_BUCKETS: usize = 160;

/// Returns the normalized `[0, 1]` amplitude envelope of a built-in synthetic
/// clip for timeline waveform painting (`None` for unknown clip names).
pub fn waveform_peaks(clip_name: &str) -> Option<Vec<f32>> {
    use std::sync::OnceLock;
    static CACHE: OnceLock<Vec<(&'static str, Vec<f32>)>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| {
        let mut out = Vec::new();
        if let Ok(clips) = device_clips() {
            for (name, clip) in clips {
                let channels = usize::from(clip.channels()).max(1);
                let frames = clip.frames();
                let samples = clip.samples();
                let mut peaks = vec![0.0f32; WAVEFORM_BUCKETS];
                if frames > 0 {
                    for (bucket, peak) in peaks.iter_mut().enumerate() {
                        let start = bucket * frames / WAVEFORM_BUCKETS;
                        let end = ((bucket + 1) * frames / WAVEFORM_BUCKETS).max(start + 1);
                        for frame in start..end.min(frames) {
                            let mut mono = 0.0f32;
                            for channel in 0..channels {
                                if let Some(sample) = samples.get(frame * channels + channel) {
                                    mono += sample.abs();
                                }
                            }
                            *peak = peak.max(mono / channels as f32);
                        }
                    }
                }
                let max = peaks.iter().copied().fold(0.0f32, f32::max);
                if max > 1.0e-6 {
                    for peak in &mut peaks {
                        *peak = (*peak / max).clamp(0.0, 1.0);
                    }
                }
                out.push((name, peaks));
            }
        }
        out
    });
    cache
        .iter()
        .find(|(name, _)| *name == clip_name)
        .map(|(_, peaks)| peaks.clone())
}

/// Returns the five synthetic slice clips `(name, clip)` for audio device
/// playback on a separate render thread.
pub fn device_clips() -> Result<Vec<(&'static str, Clip)>, SliceError> {
    Ok(vec![
        (SENTINEL_HUM_CLIP, hum_clip()?),
        (COLLECT_CLIP, sweep_clip(0.30, 880.0, 1_760.0, 0.80, 1.2)?),
        (PULSE_CLIP, sweep_clip(0.10, 440.0, 330.0, 0.30, 2.0)?),
        (
            WIN_CLIP,
            chord_clip(0.85, &[(523.25, 0.35), (659.25, 0.30), (783.99, 0.30)], 1.5)?,
        ),
        (
            LOSE_CLIP,
            chord_clip(0.80, &[(392.0, 0.35), (311.13, 0.30), (233.08, 0.30)], 1.5)?,
        ),
    ])
}

fn build_scene_audio() -> Result<SceneAudio, SliceError> {
    let mut audio = SceneAudio::new(AUDIO_SAMPLE_RATE, AUDIO_CHANNELS)?;
    audio.set_voice_limits(24, 8)?;
    audio.register_clip(SENTINEL_HUM_CLIP, hum_clip()?)?;
    audio.register_clip(COLLECT_CLIP, sweep_clip(0.30, 880.0, 1_760.0, 0.80, 1.2)?)?;
    audio.register_clip(PULSE_CLIP, sweep_clip(0.10, 440.0, 330.0, 0.30, 2.0)?)?;
    audio.register_clip(
        WIN_CLIP,
        chord_clip(0.85, &[(523.25, 0.35), (659.25, 0.30), (783.99, 0.30)], 1.5)?,
    )?;
    audio.register_clip(
        LOSE_CLIP,
        chord_clip(0.80, &[(392.0, 0.35), (311.13, 0.30), (233.08, 0.30)], 1.5)?,
    )?;
    Ok(audio)
}

fn sweep_clip(
    seconds: f32,
    start_hz: f32,
    end_hz: f32,
    gain: f32,
    decay: f32,
) -> Result<Clip, trit_audio::AudioError> {
    let frames = ((seconds * AUDIO_SAMPLE_RATE as f32).round() as usize).max(1);
    let attack_frames = ((0.008 * AUDIO_SAMPLE_RATE as f32).round() as usize).max(1);
    let mut samples = Vec::with_capacity(frames);
    let mut phase = 0.0f32;
    let step = std::f32::consts::TAU / AUDIO_SAMPLE_RATE as f32;
    for index in 0..frames {
        let t = index as f32 / frames as f32;
        let frequency = start_hz + (end_hz - start_hz) * t;
        phase += frequency * step;
        let attack = (index as f32 / attack_frames as f32).min(1.0);
        let envelope = attack * (1.0 - t).max(0.0).powf(decay);
        samples.push(phase.sin() * gain * envelope);
    }
    Clip::new(AUDIO_SAMPLE_RATE, 1, samples)
}

fn chord_clip(
    seconds: f32,
    tones: &[(f32, f32)],
    decay: f32,
) -> Result<Clip, trit_audio::AudioError> {
    let frames = ((seconds * AUDIO_SAMPLE_RATE as f32).round() as usize).max(1);
    let attack_frames = ((0.008 * AUDIO_SAMPLE_RATE as f32).round() as usize).max(1);
    let mut samples = Vec::with_capacity(frames);
    for index in 0..frames {
        let t = index as f32 / frames as f32;
        let attack = (index as f32 / attack_frames as f32).min(1.0);
        let envelope = attack * (1.0 - t).max(0.0).powf(decay);
        let time = index as f32 / AUDIO_SAMPLE_RATE as f32;
        let mut sample = 0.0f32;
        for &(frequency, amplitude) in tones {
            sample += (std::f32::consts::TAU * frequency * time).sin() * amplitude;
        }
        samples.push(sample * envelope);
    }
    Clip::new(AUDIO_SAMPLE_RATE, 1, samples)
}

fn hum_clip() -> Result<Clip, trit_audio::AudioError> {
    // Whole cycles over exactly one second keep the loop seam continuous.
    let frames = AUDIO_SAMPLE_RATE as usize;
    let mut samples = Vec::with_capacity(frames);
    for index in 0..frames {
        let phase = std::f32::consts::TAU * index as f32 / AUDIO_SAMPLE_RATE as f32;
        let sample = (phase * 110.0).sin() * 0.35 + (phase * 220.0).sin() * 0.18;
        samples.push(sample);
    }
    Clip::new(AUDIO_SAMPLE_RATE, 1, samples)
}

#[cfg(test)]
mod tests {
    use super::*;
    use trit_audio::SpatialError;
    use trit_scene::{SceneError, Transform};

    fn speaker_scene(position: [i64; 3], clip: &str) -> Scene {
        let mut scene = Scene::new();
        let speaker = scene.spawn_named("speaker").unwrap();
        scene
            .set_transform(speaker, Transform::from_translation(position))
            .unwrap();
        scene
            .set_component(
                speaker,
                AUDIO_LOOP_COMPONENT,
                ComponentValue::Text(clip.to_owned()),
            )
            .unwrap();
        scene
    }

    #[test]
    fn clip_bank_registers_all_five_synthetic_clips() {
        let audio = SliceAudio::new().unwrap();
        for clip in SLICE_CLIPS {
            assert!(audio.has_clip(clip), "missing clip {clip}");
        }
        assert_eq!(audio.active_voices_count(), 0);
        assert_eq!(audio.stats().rendered_frames, 0);
    }

    #[test]
    fn spatial_loop_voices_follow_listener_yaw_and_entity_motion() {
        let mut scene = speaker_scene([3_000, 1_600, 0], SENTINEL_HUM_CLIP);
        let speaker = scene.entities()[0];
        let mut audio = SliceAudio::new().unwrap();
        audio.reset_loops(&scene).unwrap();
        assert_eq!(audio.active_voices_count(), 1);
        let voice = audio.active_voices()[0].clone();
        assert_eq!(voice.event, SENTINEL_HUM_CLIP);
        assert!(voice.looping);
        assert_eq!(voice.position_mm, Some([3_000, 1_600, 0]));

        audio
            .advance(&scene, [0, 1_600, 0], 0.0, 16_666_666)
            .expect("advance audio");
        let voice = audio.active_voices()[0].clone();
        assert!(voice.pan > 0.5, "speaker at +X pans right: {}", voice.pan);
        assert!(voice.gain > 0.0);
        assert!(audio.stats().last_peak > 0.0, "hum renders audible PCM");
        assert!(audio.stats().rendered_frames > 0);

        // Yaw 180 degrees flips the right vector to -X, so the pan flips too.
        audio
            .advance(&scene, [0, 1_600, 0], 180.0, 16_666_666)
            .unwrap();
        let voice = audio.active_voices()[0].clone();
        assert!(voice.pan < -0.5, "turned around pans left: {}", voice.pan);

        // Moving the speaker updates the existing loop voice position.
        scene
            .set_transform(speaker, Transform::from_translation([-3_000, 1_600, 0]))
            .unwrap();
        audio
            .advance(&scene, [0, 1_600, 0], 0.0, 16_666_666)
            .unwrap();
        let voice = audio.active_voices()[0].clone();
        assert_eq!(voice.position_mm, Some([-3_000, 1_600, 0]));
        assert!(voice.pan < -0.5);
    }

    #[test]
    fn one_shot_events_spatialize_render_and_finish_while_loops_persist() {
        let scene = speaker_scene([4_000, 1_600, 0], SENTINEL_HUM_CLIP);
        let mut audio = SliceAudio::new().unwrap();
        audio.reset_loops(&scene).unwrap();
        audio.trigger_collect([2_000, 1_600, 0]).unwrap();
        audio.trigger_pulse().unwrap();
        audio.trigger_win().unwrap();
        audio.trigger_lose().unwrap();
        assert_eq!(audio.stats().events_posted, 5);
        audio
            .advance(&scene, [0, 1_600, 0], 0.0, 16_666_666)
            .unwrap();
        let events: Vec<String> = audio
            .active_voices()
            .into_iter()
            .map(|voice| voice.event)
            .collect();
        assert_eq!(events.len(), 5, "hum plus four one-shots: {events:?}");
        for expected in [
            SENTINEL_HUM_CLIP,
            COLLECT_CLIP,
            PULSE_CLIP,
            WIN_CLIP,
            LOSE_CLIP,
        ] {
            assert!(
                events.iter().any(|event| event == expected),
                "missing {expected}"
            );
        }
        let collect = audio
            .active_voices()
            .into_iter()
            .find(|voice| voice.event == COLLECT_CLIP)
            .unwrap();
        assert!(
            collect.pan > 0.5,
            "collect at +X pans right: {}",
            collect.pan
        );
        assert_eq!(audio.stats().dropped_missing_clip, 0);
        assert_eq!(audio.stats().dropped_limit, 0);
        assert!(audio.stats().last_peak > 0.0);

        // Render ~2.4 seconds: every one-shot finishes and is pruned, the
        // looping hum stays active.
        for _ in 0..140 {
            audio
                .advance(&scene, [0, 1_600, 0], 0.0, 16_666_666)
                .unwrap();
        }
        let voices = audio.active_voices();
        assert_eq!(voices.len(), 1, "only the hum loop remains: {voices:?}");
        assert_eq!(voices[0].event, SENTINEL_HUM_CLIP);
        assert!(voices[0].looping);
        assert_eq!(audio.rendered_blocks(), 141);
        assert!(audio.stats().rendered_frames >= 141 * 799);
    }

    #[test]
    fn reset_loops_discards_old_voices_and_skips_unknown_clips() {
        let mut audio = SliceAudio::new().unwrap();
        audio
            .reset_loops(&speaker_scene([1_000, 1_600, 0], "not_a_clip"))
            .unwrap();
        assert_eq!(audio.active_voices_count(), 0);
        assert_eq!(audio.stats().events_posted, 0);

        audio.trigger_win().unwrap();
        audio
            .advance(
                &speaker_scene([1_000, 1_600, 0], SENTINEL_HUM_CLIP),
                [0, 1_600, 0],
                0.0,
                16_666_666,
            )
            .unwrap();
        assert_eq!(audio.active_voices_count(), 1);

        audio
            .reset_loops(&speaker_scene([2_000, 1_600, 0], SENTINEL_HUM_CLIP))
            .unwrap();
        let voices = audio.active_voices();
        assert_eq!(voices.len(), 1);
        assert_eq!(voices[0].event, SENTINEL_HUM_CLIP);
        assert_eq!(audio.stats().events_posted, 1);
        assert_eq!(audio.stats().rendered_frames, 0);
    }

    #[test]
    fn advance_clamps_pcm_block_and_reports_errors_for_unknown_voice_scene() {
        let scene = Scene::new();
        let mut audio = SliceAudio::new().unwrap();
        audio.reset_loops(&scene).unwrap();
        audio.advance(&scene, [0, 0, 0], 0.0, 0).unwrap();
        assert_eq!(audio.stats().rendered_frames, 32);
        audio
            .advance(&scene, [0, 0, 0], 0.0, 10_000_000_000)
            .unwrap();
        assert_eq!(audio.stats().rendered_frames, 32 + 4096);
    }

    #[test]
    fn audio_error_types_convert_into_slice_error() {
        let error: SliceError = SpatialError::QueueFull.into();
        assert!(error.to_string().contains("pending audio event queue"));

        fn assert_scene_error_convertible(error: SceneError) -> SliceError {
            error.into()
        }
        let converted = assert_scene_error_convertible(SceneError::EntityNotFound(EntityId(9)));
        assert!(converted.to_string().contains("scene"));
    }
}
