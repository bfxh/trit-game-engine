//! Real audio output for the game window: a background WASAPI render stream
//! that mixes the slice clip bank independently of the frame loop.
//!
//! The frame loop keeps driving its deterministic `SliceAudio` (spatial logic,
//! voice stats). This module mirrors the audible part onto the default output
//! device: a quiet looping sentinel hum while gameplay is active plus one-shot
//! collect / pulse / win / lose cues. When no device endpoint is available the
//! game continues silently with a log warning.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Sender};

use trit_audio::{Bus, Clip, Mixer, VoiceConfig, VoiceId};
use trit_audio_device::{DeviceError, DeviceInfo, DeviceStream};

use crate::slice_audio::{
    COLLECT_CLIP, LOSE_CLIP, PULSE_CLIP, SENTINEL_HUM_CLIP, WIN_CLIP, device_clips,
};

enum DeviceCmd {
    Active(bool),
    SetLoop(bool),
    Collect,
    Pulse,
    Win,
    Lose,
}

struct DeviceState {
    mixer: Mixer,
    clips: Vec<(&'static str, Clip)>,
    loop_voice: Option<VoiceId>,
    loop_enabled: bool,
    active: bool,
    mix_channels: u16,
    scratch: Vec<f32>,
}

impl DeviceState {
    fn new(sample_rate: u32, channels: u16) -> Option<Self> {
        let mix_channels = if channels <= 1 { 1 } else { 2 };
        let mixer = Mixer::new(sample_rate, mix_channels).ok()?;
        let clips = device_clips().ok()?;
        Some(Self {
            mixer,
            clips,
            loop_voice: None,
            loop_enabled: true,
            active: false,
            mix_channels,
            scratch: Vec::new(),
        })
    }

    fn clip(&self, name: &str) -> Option<Clip> {
        self.clips
            .iter()
            .find(|(clip_name, _)| *clip_name == name)
            .map(|(_, clip)| clip.clone())
    }

    fn add_one_shot(&mut self, name: &str, gain: f32) {
        let Some(clip) = self.clip(name) else {
            return;
        };
        let _ = self.mixer.add_voice(
            &clip,
            VoiceConfig {
                gain,
                pan: 0.0,
                looping: false,
                bus: Bus::Sfx,
            },
        );
    }

    fn sync_loop(&mut self) {
        if self.active && self.loop_enabled {
            if self.loop_voice.is_none()
                && let Some(clip) = self.clip(SENTINEL_HUM_CLIP)
                && let Ok(voice) = self.mixer.add_voice(
                    &clip,
                    VoiceConfig {
                        gain: 0.28,
                        pan: 0.0,
                        looping: true,
                        bus: Bus::Music,
                    },
                )
            {
                self.loop_voice = Some(voice);
            }
        } else if let Some(voice) = self.loop_voice.take() {
            let _ = self.mixer.stop_voice(voice);
        }
    }

    fn handle(&mut self, command: DeviceCmd) {
        match command {
            DeviceCmd::Active(active) => {
                self.active = active;
                self.sync_loop();
            }
            DeviceCmd::SetLoop(enabled) => {
                self.loop_enabled = enabled;
                self.sync_loop();
            }
            DeviceCmd::Collect => self.add_one_shot(COLLECT_CLIP, 0.9),
            DeviceCmd::Pulse => self.add_one_shot(PULSE_CLIP, 0.25),
            DeviceCmd::Win => self.add_one_shot(WIN_CLIP, 0.85),
            DeviceCmd::Lose => self.add_one_shot(LOSE_CLIP, 0.85),
        }
    }

    fn render(&mut self, out: &mut [f32], channels: u16) {
        let channels = usize::from(channels.max(1));
        let frames = out.len() / channels;
        if frames == 0 {
            return;
        }
        if self.mix_channels == channels as u16 {
            let _ = self.mixer.render(&mut out[..frames * channels]);
            return;
        }
        self.scratch.resize(frames * 2, 0.0);
        let _ = self.mixer.render(&mut self.scratch);
        out.fill(0.0);
        if channels == 1 {
            for (frame, sample) in out.iter_mut().enumerate().take(frames) {
                *sample = (self.scratch[frame * 2] + self.scratch[frame * 2 + 1]) * 0.5;
            }
        } else {
            for (frame, dst) in out.chunks_exact_mut(channels).enumerate().take(frames) {
                dst[0] = self.scratch[frame * 2];
                dst[1] = self.scratch[frame * 2 + 1];
            }
        }
    }
}

/// Handle to the live audio output stream owned by the game window.
pub struct DeviceAudio {
    tx: Sender<DeviceCmd>,
    _stream: DeviceStream,
    info: DeviceInfo,
    active: AtomicBool,
}

impl DeviceAudio {
    /// Opens the default output endpoint and starts the render thread.
    pub fn open() -> Result<Self, DeviceError> {
        let (tx, rx) = mpsc::channel::<DeviceCmd>();
        let mut state: Option<DeviceState> = None;
        let stream = DeviceStream::open_default(move |out, sample_rate, channels| {
            if state.is_none() {
                state = DeviceState::new(sample_rate, channels);
            }
            while let Ok(command) = rx.try_recv() {
                if let Some(state) = state.as_mut() {
                    state.handle(command);
                }
            }
            match state.as_mut() {
                Some(state) => state.render(out, channels),
                None => out.fill(0.0),
            }
        })?;
        let info = stream.info().clone();
        Ok(Self {
            tx,
            _stream: stream,
            info,
            active: AtomicBool::new(false),
        })
    }

    /// Negotiated device mix format.
    pub fn info(&self) -> &DeviceInfo {
        &self.info
    }

    /// Enables/disables playback with the game loop (paused game → silence).
    pub fn set_active(&self, active: bool) {
        if self.active.swap(active, Ordering::AcqRel) != active {
            let _ = self.tx.send(DeviceCmd::Active(active));
        }
    }

    /// Enables/disables the looping sentinel hum (scene mode vs world mode).
    pub fn set_loop(&self, enabled: bool) {
        let _ = self.tx.send(DeviceCmd::SetLoop(enabled));
    }

    /// Plays the crystal pickup cue.
    pub fn trigger_collect(&self) {
        let _ = self.tx.send(DeviceCmd::Collect);
    }

    /// Plays the soft ambient pulse cue.
    pub fn trigger_pulse(&self) {
        let _ = self.tx.send(DeviceCmd::Pulse);
    }

    /// Plays the mission-complete chord.
    pub fn trigger_win(&self) {
        let _ = self.tx.send(DeviceCmd::Win);
    }

    /// Plays the out-of-time signal.
    pub fn trigger_lose(&self) {
        let _ = self.tx.send(DeviceCmd::Lose);
    }
}

/// Helper used by tests and callers that want the render-thread command queue
/// without opening hardware: drains commands into a `DeviceState`.
#[cfg(test)]
fn drain_for_test(rx: &mpsc::Receiver<DeviceCmd>, state: &mut DeviceState) {
    while let Ok(command) = rx.try_recv() {
        state.handle(command);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_state_mixes_stereo_and_folds_to_mono() {
        let mut state = DeviceState::new(48_000, 2).expect("device state");
        state.handle(DeviceCmd::Active(true));
        assert!(state.loop_voice.is_some());
        state.handle(DeviceCmd::Collect);
        let mut stereo = vec![0.0_f32; 480 * 2];
        state.render(&mut stereo, 2);
        assert!(stereo.iter().any(|sample| sample.abs() > 1.0e-4));
        assert!(stereo.iter().all(|sample| sample.abs() <= 1.0));

        let mut mono = vec![0.0_f32; 480];
        state.render(&mut mono, 1);
        assert!(mono.iter().any(|sample| sample.abs() > 1.0e-4));
        let mut surround = vec![0.0_f32; 480 * 6];
        state.render(&mut surround, 6);
        assert!(
            surround
                .iter()
                .step_by(6)
                .any(|sample| sample.abs() > 1.0e-4)
        );
        assert!(
            surround
                .iter()
                .skip(2)
                .step_by(6)
                .all(|sample| *sample == 0.0)
        );

        // Pausing stops the loop voice; resuming restores it.
        state.handle(DeviceCmd::Active(false));
        assert!(state.loop_voice.is_none());
        let mut after = vec![0.0_f32; 480 * 2];
        state.render(&mut after, 2);
        state.handle(DeviceCmd::Active(true));
        assert!(state.loop_voice.is_some());
    }

    #[test]
    fn drain_helper_is_exhaustive() {
        let (tx, rx) = mpsc::channel();
        tx.send(DeviceCmd::Pulse).unwrap();
        tx.send(DeviceCmd::Win).unwrap();
        let mut state = DeviceState::new(48_000, 2).expect("device state");
        drain_for_test(&rx, &mut state);
        let mut out = vec![0.0_f32; 2400 * 2];
        state.render(&mut out, 2);
        assert!(out.iter().any(|sample| sample.abs() > 1.0e-4));
    }
}
