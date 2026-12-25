use std::f64::consts::PI;
use std::fs;
use std::time::{Duration, Instant};

use sdl2::audio::{AudioQueue, AudioSpecDesired};
use sdl2::AudioSubsystem;

use crate::config::{self, ConfigVal};

const SHADOW_BOLT_LAUNCH_WAV: &[u8] = include_bytes!("../assets/sounds/shadow_bolt_launch.wav");

fn parse_wav_s16_le(bytes: &[u8]) -> Option<Vec<i16>> {
    if bytes.len() < 44 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return None;
    }
    let mut pos = 12;
    while pos + 8 <= bytes.len() {
        let id = &bytes[pos..pos + 4];
        let size = u32::from_le_bytes([
            bytes[pos + 4],
            bytes[pos + 5],
            bytes[pos + 6],
            bytes[pos + 7],
        ]) as usize;
        let data_start = pos + 8;
        let data_end = data_start.saturating_add(size).min(bytes.len());
        if id == b"data" {
            let mut samples = Vec::with_capacity((data_end - data_start) / 2);
            let mut i = data_start;
            while i + 1 < data_end {
                samples.push(i16::from_le_bytes([bytes[i], bytes[i + 1]]));
                i += 2;
            }
            return if samples.is_empty() { None } else { Some(samples) };
        }
        pos = data_start + size + (size & 1);
    }
    None
}

fn load_launch_sound() -> Vec<i16> {
    let custom = config::config_dir().join("launch.wav");
    if let Ok(raw) = fs::read(&custom) {
        if let Some(pcm) = parse_wav_s16_le(&raw) {
            return pcm;
        }
    }
    parse_wav_s16_le(SHADOW_BOLT_LAUNCH_WAV)
        .unwrap_or_else(|| SoundSystem::synth_sine(22050, 0.22, 440.0, 880.0, 0.16, 0.35))
}

pub struct SoundSystem {
    queue: Option<AudioQueue<i16>>,
    pub muted: bool,
    playing_until: Option<Instant>,
    nav_tick: Vec<i16>,
    launch_confirm: Vec<i16>,
    details_confirm: Vec<i16>,
    toggle_blip: Vec<i16>,
    back_thud: Vec<i16>,
}

impl SoundSystem {
    pub fn new(audio_sub: Option<&AudioSubsystem>) -> Self {
        let queue = audio_sub.and_then(|sub| {
            let spec = AudioSpecDesired {
                freq: Some(22050),
                channels: Some(1),
                samples: Some(512),
            };
            let q = sub.open_queue::<i16, _>(None, &spec).ok()?;
            q.pause();
            Some(q)
        });

        Self {
            queue,
            muted: config::get_bool("general", "muted"),
            playing_until: None,
            nav_tick: Self::synth_sine(22050, 0.028, 340.0, 340.0, 0.10, 0.55),
            launch_confirm: load_launch_sound(),
            details_confirm: Self::synth_sine(22050, 0.085, 220.0, 260.0, 0.11, 0.5),
            toggle_blip: Self::synth_sine(22050, 0.055, 520.0, 660.0, 0.10, 0.5),
            back_thud: Self::synth_sine(22050, 0.12, 170.0, 120.0, 0.13, 0.6),
        }
    }

    pub fn update(&mut self) {
        if let Some(until) = self.playing_until {
            if Instant::now() >= until {
                if let Some(ref q) = self.queue {
                    if q.size() == 0 {
                        q.pause();
                        self.playing_until = None;
                    }
                } else {
                    self.playing_until = None;
                }
            }
        }
    }

    pub fn toggle_mute(&mut self) -> bool {
        self.muted = !self.muted;
        config::set_val("general", "muted", ConfigVal::Bool(self.muted));
        if self.muted {
            if let Some(ref q) = self.queue {
                q.clear();
                q.pause();
            }
            self.playing_until = None;
        } else {
            self.play_toggle();
        }
        self.muted
    }

    fn synth_sine(
        sample_rate: usize,
        duration: f64,
        freq_start: f64,
        freq_end: f64,
        amp: f64,
        fade_ratio: f64,
    ) -> Vec<i16> {
        let n = (sample_rate as f64 * duration) as usize;
        if n == 0 {
            return Vec::new();
        }
        let attack_len = ((sample_rate as f64) * 0.003).max(1.0) as usize;
        let fade_len = ((n as f64) * fade_ratio) as usize;
        let fade_start = n.saturating_sub(fade_len);
        let mut out = Vec::with_capacity(n);
        let mut phase = 0.0f64;
        for i in 0..n {
            let frac = if n > 1 {
                (i as f64) / ((n - 1) as f64)
            } else {
                0.0
            };
            let freq = freq_start + (freq_end - freq_start) * frac;
            phase += 2.0 * PI * freq / (sample_rate as f64);
            let mut sample = phase.sin() * amp;
            if i < attack_len {
                sample *= (i as f64) / (attack_len as f64);
            }
            if i >= fade_start && fade_len > 1 {
                let fade_idx = i - fade_start;
                let fade = 1.0 - (fade_idx as f64) / ((fade_len - 1) as f64);
                sample *= fade;
            }
            out.push((sample * 32767.0).clamp(-32767.0, 32767.0) as i16);
        }
        out
    }

    fn play(&mut self, buf: &[i16]) {
        if self.muted {
            return;
        }
        if let Some(ref q) = self.queue {
            if q.size() > (buf.len() * 4) as u32 {
                q.clear();
            }
            q.resume();
            let _ = q.queue_audio(buf);
            let dur_ms = ((buf.len() as u64) * 1000 / 22050) + 120;
            self.playing_until = Some(Instant::now() + Duration::from_millis(dur_ms));
        }
    }

    pub fn play_nav(&mut self) {
        let buf = self.nav_tick.clone();
        self.play(&buf);
    }

    pub fn play_launch(&mut self) {
        if let Some(ref q) = self.queue {
            q.clear();
        }
        let buf = self.launch_confirm.clone();
        self.play(&buf);
    }

    pub fn play_details_confirm(&mut self) {
        let buf = self.details_confirm.clone();
        self.play(&buf);
    }

    pub fn play_toggle(&mut self) {
        let buf = self.toggle_blip.clone();
        self.play(&buf);
    }

    pub fn play_back(&mut self) {
        let buf = self.back_thud.clone();
        self.play(&buf);
    }
}
