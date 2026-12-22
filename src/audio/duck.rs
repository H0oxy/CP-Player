//! Detect microphone activity locally. No input samples leave the callback.
use super::{RATE, scale};
use anyhow::{Context, Result};
use cpal::{
    Device, ErrorKind, FromSample, SampleFormat, SizedSample, Stream, StreamConfig,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use serde_json::Value;
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering::Relaxed},
    },
    time::{Duration, Instant},
};
use tokio::sync::{oneshot, watch};

#[cfg(test)]
mod tests;

const OFF: u8 = 0;
const OPENING: u8 = 1;
const LISTENING: u8 = 2;
const FAILED: u8 = 3;

pub fn inputs() -> Vec<String> {
    cpal::default_host()
        .input_devices()
        .into_iter()
        .flatten()
        .filter_map(|d| Some(d.description().ok()?.name().to_owned()))
        .collect()
}

struct State {
    device: watch::Sender<Option<String>>,
    status: AtomicU8,
    start: Instant,
    voice_until: AtomicU64,
    hold_ms: AtomicU64,
    release_frames: AtomicU32,
    remaining: [AtomicU32; 2],
    threshold: AtomicU32,
    reduction: AtomicU32,
    monitor: AtomicBool,
    // Preserve the ramp across a gapless handoff without retaining old PCM.
    gains: [AtomicU32; 2],
}

#[derive(Clone)]
pub struct Ducker(Arc<State>);

impl Default for Ducker {
    fn default() -> Self {
        Self(Arc::new(State {
            device: watch::channel(None).0,
            status: AtomicU8::new(OFF),
            start: Instant::now(),
            voice_until: AtomicU64::new(0),
            hold_ms: AtomicU64::new(1200),
            release_frames: AtomicU32::new(0),
            remaining: [const { AtomicU32::new(0) }; 2],
            threshold: AtomicU32::new(0),
            reduction: AtomicU32::new(1f32.to_bits()),
            monitor: AtomicBool::new(false),
            gains: [const { AtomicU32::new(1f32.to_bits()) }; 2],
        }))
    }
}

impl Ducker {
    pub fn configure(&self, s: &Value) {
        let threshold = s["ducking_threshold"].as_f64().unwrap_or(-36.) as f32;
        let reduction = s["ducking_reduction"].as_f64().unwrap_or(12.) as f32;
        // The detector compares mean-square power. The mixer scales amplitude.
        self.0
            .threshold
            .store(10f32.powf(threshold / 10.).to_bits(), Relaxed);
        let floor = 10f32.powf(-reduction / 20.);
        self.0.reduction.store(floor.to_bits(), Relaxed);
        self.0
            .hold_ms
            .store(s["ducking_hold_ms"].as_u64().unwrap_or(1200), Relaxed);
        let release = s["ducking_release_ms"]
            .as_u64()
            .unwrap_or(900)
            .clamp(100, 3000);
        self.0
            .release_frames
            .store((RATE as u64 * release / 1000) as u32, Relaxed);
        self.0.monitor.store(s["ducking_monitor"] == true, Relaxed);
        let selected = (s["ducking"] == true)
            .then(|| s["ducking_device"].as_str().unwrap_or_default().to_owned());
        self.0.device.send_if_modified(|old| {
            if *old == selected {
                return false;
            }
            self.0
                .status
                .store(if selected.is_some() { OPENING } else { OFF }, Relaxed);
            *old = selected;
            true
        });
    }

    fn millis(&self) -> u64 {
        self.0.start.elapsed().as_millis() as u64
    }

    pub fn status(&self) -> &'static str {
        match self.0.status.load(Relaxed) {
            LISTENING if self.0.voice_until.load(Relaxed) > self.millis() => "speaking",
            LISTENING => "listening",
            OPENING => "connecting",
            FAILED => "unavailable",
            _ => "off",
        }
    }

    // One watcher per player. Enabling or changing the input opens a new
    // stream. Volume, threshold and track changes leave the device alone.
    pub async fn run(self) {
        let mut selected = self.0.device.subscribe();
        loop {
            let input = selected.borrow_and_update().clone();
            let Some(name) = input else {
                if selected.changed().await.is_err() {
                    return;
                }
                continue;
            };
            let (failure, failed) = oneshot::channel();
            let duck = self.clone();
            let opened = tokio::task::spawn_blocking(move || duck.open(&name, failure)).await;
            if let Ok(Ok(stream)) = opened {
                // A slow device open must not overwrite a newer selection.
                if !self.publish(&selected, LISTENING) {
                    continue;
                }
                let changed = tokio::select! {
                    _ = selected.changed() => true,
                    _ = failed => false,
                };
                drop(stream);
                if changed {
                    continue;
                }
            }
            if self.publish(&selected, FAILED) {
                tokio::select! {
                    _ = selected.changed() => {},
                    _ = tokio::time::sleep(Duration::from_secs(5)) => {},
                }
            }
        }
    }

    fn publish(&self, selected: &watch::Receiver<Option<String>>, status: u8) -> bool {
        let current = selected.borrow();
        if current.has_changed() {
            return false;
        }
        self.0.voice_until.store(0, Relaxed);
        self.0.status.store(status, Relaxed);
        true
    }

    fn open(self, name: &str, failure: oneshot::Sender<()>) -> Result<Stream> {
        let host = cpal::default_host();
        let device = if name.is_empty() {
            host.default_input_device()
        } else {
            host.input_devices()?
                .find(|d| d.description().is_ok_and(|info| info.name() == name))
        }
        .context("no microphone")?;
        let format = device.default_input_config()?;
        let config = format.config();
        match format.sample_format() {
            SampleFormat::F32 => self.start::<f32>(device, config, failure),
            SampleFormat::I16 => self.start::<i16>(device, config, failure),
            SampleFormat::U16 => self.start::<u16>(device, config, failure),
            SampleFormat::I32 => self.start::<i32>(device, config, failure),
            SampleFormat::F64 => self.start::<f64>(device, config, failure),
            _ => anyhow::bail!("unsupported microphone format"),
        }
    }

    fn start<T: SizedSample>(
        self,
        device: Device,
        config: StreamConfig,
        failure: oneshot::Sender<()>,
    ) -> Result<Stream>
    where
        f32: FromSample<T>,
    {
        let mut meter = Meter::new(config.sample_rate, config.channels);
        let mut failure = Some(failure);
        let stream = device.build_input_stream(
            config,
            move |samples: &[T], _| {
                let threshold = f32::from_bits(self.0.threshold.load(Relaxed));
                if meter.active(samples, threshold) {
                    self.extend_voice(self.millis());
                }
            },
            move |error| {
                if !matches!(error.kind(), ErrorKind::Xrun | ErrorKind::RealtimeDenied)
                    && let Some(failed) = failure.take()
                {
                    let _ = failed.send(());
                }
            },
            None,
        )?;
        stream.play()?;
        Ok(stream)
    }

    fn extend_voice(&self, now: u64) {
        self.0
            .voice_until
            .store(now + self.0.hold_ms.load(Relaxed), Relaxed);
    }

    pub(super) fn block(&self, separate: bool) -> Block<'_> {
        let target = if self.status() == "speaking" {
            f32::from_bits(self.0.reduction.load(Relaxed))
        } else {
            1.
        };
        let own = if separate && !self.0.monitor.load(Relaxed) {
            1.
        } else {
            target
        };
        let gains = self
            .0
            .gains
            .each_ref()
            .map(|g| f32::from_bits(g.load(Relaxed)));
        Block {
            state: &self.0,
            bypass: target == 1. && gains == [1., 1.],
            gains,
            targets: [own, target],
            release_frames: self.0.release_frames.load(Relaxed),
            remaining: self.0.remaining.each_ref().map(|n| n.load(Relaxed)),
            steps: [0.; 2],
            span: [0; 2],
        }
    }
}

// Require two consecutive 10 ms windows above threshold so one click
// cannot trigger a fade. Windows can span input callbacks.
struct Meter {
    window: usize,
    count: usize,
    power: f64,
    hot: bool,
    tail: u8,
}

impl Meter {
    fn new(rate: u32, channels: u16) -> Self {
        Self {
            window: (rate as usize / 100 * channels as usize).max(1),
            count: 0,
            power: 0.,
            hot: false,
            tail: 0,
        }
    }

    fn active<T: SizedSample>(&mut self, samples: &[T], threshold: f32) -> bool
    where
        f32: FromSample<T>,
    {
        let mut active = false;
        for &s in samples {
            let x = f64::from(s.to_sample::<f32>());
            self.power += x * x;
            self.count += 1;
            if self.count == self.window {
                let limit = f64::from(threshold) * self.window as f64;
                let above = self.power > limit;
                // Follow quieter syllables (down to -6 dB) for at most 250 ms
                // after confirmed speech. Room tone cannot extend this window.
                if self.hot && above {
                    self.tail = 25;
                    active = true;
                } else if self.tail > 0 {
                    self.tail -= 1;
                    active |= self.power > limit * 0.25;
                }
                self.hot = above;
                self.count = 0;
                self.power = 0.;
            }
        }
        active
    }
}

// Only the primary CPAL callback advances the smooth envelope. Apply it
// once to the final mix, before the hardware mirror and OBS paths diverge.
pub(super) struct Block<'a> {
    state: &'a State,
    bypass: bool,
    gains: [f32; 2],
    targets: [f32; 2],
    release_frames: u32,
    remaining: [u32; 2],
    steps: [f32; 2],
    span: [u32; 2],
}

impl Block<'_> {
    pub(super) fn split(&mut self, frame: [i16; 2]) -> ([i16; 2], [i16; 2]) {
        if self.bypass {
            return (frame, frame);
        }
        for i in 0..2 {
            let target = self.targets[i];
            let gain = &mut self.gains[i];
            if target <= *gain {
                *gain = (*gain - 1. / (RATE as f32 * 0.030)).max(target);
                self.remaining[i] = 0;
                continue;
            }
            // Interpolate in dB with zero slope at both ends. Recompute
            // at most every 128 frames (~3 ms), never per-sample powf.
            let left = &mut self.remaining[i];
            if *left == 0 || *left > self.release_frames {
                *left = self.release_frames.max(1);
            }
            if self.span[i] == 0 {
                let n = (*left).min(128);
                let residual = |frames| {
                    let t = frames as f64 / self.release_frames.max(1) as f64;
                    t * t * (3. - 2. * t)
                };
                let phase = 1. - residual(*left - n) / residual(*left);
                let next = *gain * (target / *gain).powf(phase as f32);
                self.steps[i] = (next - *gain) / n as f32;
                self.span[i] = n;
            }
            *left -= 1;
            self.span[i] -= 1;
            *gain = if *left == 0 {
                target
            } else {
                (*gain + self.steps[i]).min(target)
            };
        }
        (scale(frame, self.gains[0]), scale(frame, self.gains[1]))
    }
}

impl Drop for Block<'_> {
    fn drop(&mut self) {
        if !self.bypass {
            for (saved, value) in self.state.gains.iter().zip(self.gains) {
                saved.store(value.to_bits(), Relaxed);
            }
            for (saved, left) in self.state.remaining.iter().zip(self.remaining) {
                saved.store(left, Relaxed);
            }
        }
    }
}
