//! Вывод PCM 44,1 кГц, s16le, стерео. Темп и позицию задаёт устройство «себе».
use anyhow::{Context, Result, bail, ensure};
use cpal::{
    Device, ErrorKind, OutputStreamTimestamp, Stream, StreamConfig, StreamInstant,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use parking_lot::Mutex;
use std::{
    collections::VecDeque,
    sync::{Arc, Weak},
    time::{Duration, Instant},
};
use tokio::{sync::Notify, time};

const RATE: usize = 44_100;
const FRAME: usize = 4;
// Four seconds of headroom for network jitter, filled after playback
// starts. The output never waits for a full buffer before the first frame.
const CAPACITY: usize = 4 * RATE * FRAME;
const MAX_LAG: usize = RATE / 4;
const KEEP: usize = RATE / 10;
const WINDOW: usize = 2048;
pub(crate) mod crossfade;
mod devices;
pub(crate) mod duck;
mod normalize;
mod spectrum;
use devices::Devices;
pub use normalize::LiveGain;

#[derive(Debug)]
pub struct StreamUnavailable(String);

impl std::fmt::Display for StreamUnavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for StreamUnavailable {}

pub fn devices() -> Vec<String> {
    cpal::default_host()
        .output_devices()
        .into_iter()
        .flatten()
        .filter_map(|d| Some(d.description().ok()?.name().to_owned()))
        .collect()
}

fn device(name: &str) -> Result<Device> {
    let host = cpal::default_host();
    if name.is_empty() {
        return host.default_output_device().context(crate::i18n::text(
            "Нет устройства вывода",
            "No audio output device is available",
        ));
    }
    host.output_devices()?
        .find(|d| d.description().is_ok_and(|desc| desc.name() == name))
        .with_context(|| {
            crate::tr!(
                "Устройство «{name}» не найдено",
                "Audio device “{name}” was not found"
            )
        })
}

pub(crate) fn pcm_bytes(seconds: f64) -> usize {
    (seconds * RATE as f64).round() as usize * FRAME
}

pub fn pcm_time(bytes: usize) -> (f64, bool) {
    (
        (bytes / FRAME) as f64 / RATE as f64,
        bytes.is_multiple_of(FRAME),
    )
}

pub fn loudness_gain(lufs: f64, peak: f64) -> f64 {
    // Цель −14 LUFS, потолок −1 дБ, ограничителю не больше 4 дБ.
    let gain = (-14.0 - lufs).min((3.0 - peak).max(0.0));
    (gain.clamp(-15.0, 12.0) * 100.0).round() / 100.0
}

pub fn filter(gain: f64) -> Option<String> {
    if gain.abs() < 0.1 || !gain.is_finite() {
        return None;
    }
    let limiter = if gain > 0.0 {
        ",alimiter=limit=0.891:level=false"
    } else {
        ""
    };
    Some(format!("volume={gain:.2}dB{limiter}"))
}

struct Buffers {
    pcm: VecDeque<u8>,
    limit: usize,
    fade: Option<crossfade::Fade>,
    edges: crossfade::Edges,
    mirror: Option<VecDeque<[i16; 2]>>,
    bridge: Option<crate::bridge::Sender>,
    reconnect_bridge: bool,
    bridge_offset: u64,
    tail: VecDeque<[i16; 2]>,
    frames: u64,
    broadcast_stream: bool,
    audible_frames: u64,
    stream_required: bool,
    stream_frames: u64,
    stream_position: u64,
    // Each CPAL stream has its own clock. Wait for a later callback on the
    // same device to cross the playback timestamp of its final source frame.
    pending: [Option<StreamInstant>; 2],
    #[cfg(test)]
    callbacks: [Option<(Instant, Instant)>; 2],
    #[cfg(test)]
    silence: (usize, usize),
    last_frame: Option<Instant>,
    volume: [f32; 2],
    duck: duck::Ducker,
    live_gain: Option<LiveGain>,
    failure: Option<String>,
    warning: Option<String>,
}

impl Default for Buffers {
    fn default() -> Self {
        Self {
            pcm: VecDeque::with_capacity(CAPACITY),
            limit: CAPACITY,
            fade: None,
            edges: Default::default(),
            mirror: None,
            bridge: None,
            reconnect_bridge: false,
            bridge_offset: 0,
            tail: VecDeque::with_capacity(WINDOW),
            frames: 0,
            broadcast_stream: false,
            audible_frames: 0,
            stream_required: false,
            stream_frames: 0,
            stream_position: 0,
            pending: [None; 2],
            #[cfg(test)]
            callbacks: [None; 2],
            #[cfg(test)]
            silence: (0, 0),
            last_frame: None,
            volume: [0.5, 0.7],
            duck: duck::Ducker::default(),
            live_gain: None,
            failure: None,
            warning: None,
        }
    }
}

impl Buffers {
    // Обработчик устройства не читает ffmpeg. Незавершённый кадр останется
    // в очереди до следующей порции, тишина не сдвигает позицию трека.
    fn render(&mut self, out: &mut [i16]) -> usize {
        let n = (self.pcm.len() / FRAME).min(out.len() / 2);
        out[n * 2..].fill(0);
        if n == 0 {
            return 0;
        }
        // Only this primary callback advances the meter. Use the same
        // normalized stereo pair on both outputs, before user volumes.
        let mut live = self.live_gain.as_ref().map(|g| g.0.lock());
        if let Some(level) = &mut live {
            level.prime(&self.pcm);
        }
        let mut fade = self
            .fade
            .as_mut()
            .filter(|f| !f.done())
            .map(crossfade::Fade::block);
        let mut bytes = self.pcm.drain(..n * FRAME);
        let mut duck = self.duck.block(self.broadcast_stream);
        let mut next = || i16::from_le_bytes([bytes.next().unwrap(), bytes.next().unwrap()]);
        for (i, pair) in out[..n * 2].as_chunks_mut::<2>().0.iter_mut().enumerate() {
            let raw = [next(), next()];
            let frame = match &mut live {
                Some(level) => level.apply(raw),
                None => raw,
            };
            let (frame, meter) = if let Some(mix) = &mut fade {
                let mixed = mix(frame);
                (mixed, mixed)
            } else {
                (frame, raw)
            };
            if self.tail.len() == WINDOW {
                self.tail.pop_front();
            }
            self.tail.push_back(meter);
            let frame = self.edges.apply(frame, self.frames + i as u64);
            let (own, frame) = duck.split(frame);
            if let Some(copy) = &mut self.mirror {
                if copy.len() == MAX_LAG {
                    copy.drain(..MAX_LAG - KEEP);
                }
                copy.push_back(frame);
            }
            if let Some(bridge) = &mut self.bridge {
                bridge.send(scale(frame, self.volume[1]));
            }
            *pair = scale(own, self.volume[0]);
        }
        self.frames += n as u64;
        self.last_frame = Some(Instant::now());
        n
    }

    fn render_mirror(&mut self, out: &mut [i16]) -> usize {
        out.fill(0);
        if let Some(copy) = &mut self.mirror {
            let n = copy.len().min(out.len() / 2);
            if n > 0 {
                // A crossfade keeps the device's queued suffix intact. Frames
                // ahead of our first sample still belong to the previous song.
                let previous = copy.len().saturating_sub(self.frames as usize);
                self.stream_frames += n.saturating_sub(previous) as u64;
                // The queue is a contiguous suffix, even after dropping lag.
                // A dropped frame advances the source cursor, never points.
                self.stream_position = self.frames.saturating_sub((copy.len() - n) as u64);
            }
            for (pair, frame) in out.as_chunks_mut::<2>().0.iter_mut().zip(copy.drain(..n)) {
                *pair = scale(frame, self.volume[1]);
            }
            return n;
        }
        0
    }
}

fn scale(frame: [i16; 2], volume: f32) -> [i16; 2] {
    frame.map(|s| (s as f32 * volume) as i16)
}

#[derive(Clone, Default)]
pub struct Playback {
    buffers: Arc<Mutex<Buffers>>,
    consumed: Arc<Notify>,
    first: Arc<Notify>,
    idle: Option<Arc<Mutex<Weak<Devices>>>>,
}

impl Playback {
    pub fn new() -> Self {
        Self::default()
    }

    // Keep devices engine-local, but never share audio, clocks or errors.
    pub fn successor(&self) -> Self {
        let next = Self {
            idle: Some(self.idle.clone().unwrap_or_default()),
            ..Self::new()
        };
        next.buffers.lock().duck = self.ducker();
        next
    }

    pub fn ducker(&self) -> duck::Ducker {
        self.buffers.lock().duck.clone()
    }

    #[cfg(test)]
    pub fn callback_times(&self, mirror: bool) -> (Instant, Instant) {
        self.buffers.lock().callbacks[usize::from(mirror)].expect("no source frames yet")
    }

    #[cfg(test)]
    pub fn inserted_silence(&self) -> usize {
        self.buffers.lock().silence.0
    }

    pub fn played(&self) -> f64 {
        self.buffers.lock().frames as f64 / RATE as f64
    }

    pub fn require_stream(&self) {
        self.buffers.lock().stream_required = true;
    }

    pub fn normalize_live(&self, gain: LiveGain) {
        self.buffers.lock().live_gain = Some(gain);
    }

    pub fn resume_position(&self) -> f64 {
        let b = self.buffers.lock();
        let frames = if b.stream_required {
            b.stream_position
        } else {
            b.frames
        };
        frames as f64 / RATE as f64
    }

    pub async fn first_output(&self) {
        if self.heard() == 0. {
            self.first.notified().await;
        }
    }

    pub fn heard(&self) -> f64 {
        let b = self.buffers.lock();
        let frames = if b.stream_required {
            b.stream_frames
        } else {
            b.frames
        };
        frames as f64 / RATE as f64
    }

    pub fn audible_seconds(&self) -> f64 {
        self.buffers.lock().audible_frames as f64 / RATE as f64
    }

    pub fn live(&self) -> bool {
        self.buffers
            .lock()
            .last_frame
            .is_some_and(|t| t.elapsed() < Duration::from_millis(250))
    }

    pub fn volume(&self, own: f64, stream: f64) {
        self.buffers.lock().volume = [own, stream].map(|v| v.clamp(0.0, 1.0) as f32);
    }

    pub fn levels(&self) -> Vec<f32> {
        let mut samples = [[0; 2]; WINDOW];
        {
            let buf = self.buffers.lock();
            // A partially zero-padded Hann window looks like a sharp
            // broadband attack at every seek, even in a sustained note.
            if buf.tail.len() < WINDOW
                || buf
                    .last_frame
                    .is_none_or(|t| t.elapsed() >= Duration::from_millis(250))
            {
                return vec![];
            }
            let (a, b) = buf.tail.as_slices();
            samples[..a.len()].copy_from_slice(a);
            samples[a.len()..].copy_from_slice(b);
        }
        spectrum::bands(&samples)
    }

    fn render_output(&self, out: &mut [i16], mirror: bool, timestamp: OutputStreamTimestamp) {
        let mut b = self.buffers.lock();
        let first = mirror == b.stream_required
            && if mirror {
                b.stream_frames == 0
            } else {
                b.frames == 0
            };
        // A playlist may already be playing when OBS opens or the scene returns.
        // Rejoin at the current block. Requests use the strict error path below.
        if b.reconnect_bridge
            && let Some(tx) = crate::bridge::Sender::open()
        {
            b.bridge_offset = b.frames;
            b.bridge = Some(tx);
            b.reconnect_bridge = false;
        }
        let before = b.stream_frames;
        let n = if mirror {
            b.render_mirror(out)
        } else {
            b.render(out)
        };
        let mut ack = false;
        if let Some(bridge) = &b.bridge {
            if let Some(heard) = bridge.flush() {
                ack = heard > 0 && b.stream_frames == 0;
                b.stream_frames = heard;
                b.stream_position = b.bridge_offset + heard;
            } else {
                b.bridge = None;
                b.reconnect_bridge = !b.stream_required;
                b.warning = Some(
                    crate::i18n::text(
                        "Нет звука в OBS. Проверьте источник музыки в активной сцене",
                        "No audio in OBS. Check the music source in the active scene",
                    )
                    .into(),
                );
            }
        }
        // The stream's gain and clock are independent from headphone volume.
        // Count only frames the output accepted, including Bridge acknowledgements.
        if b.broadcast_stream {
            if b.volume[1] > 0. {
                b.audible_frames += b.stream_frames.saturating_sub(before);
            }
        } else if !mirror && b.volume[0] > 0. {
            b.audible_frames += n as u64;
        }
        #[cfg(test)]
        if n > 0 {
            let now = Instant::now();
            b.callbacks[usize::from(mirror)].get_or_insert((now, now)).1 = now;
        }
        // Count only speaker underruns between two valid source blocks.
        // Ignore the lead-in and the final padding of a short last block.
        #[cfg(test)]
        if !mirror && b.frames > 0 {
            if n > 0 {
                b.silence.0 += b.silence.1;
                b.silence.1 = 0;
            }
            b.silence.1 += out.len() / 2 - n;
        }
        let copied = mirror
            && n > 0
            && b.pcm.is_empty()
            && b.mirror.as_ref().is_some_and(VecDeque::is_empty);
        let end = &mut b.pending[usize::from(mirror)];
        let drained = n == 0 && end.is_some_and(|t| timestamp.callback >= t);
        if n > 0 {
            *end = Some(timestamp.playback + Duration::from_secs_f64(n as f64 / RATE as f64));
        } else if drained {
            *end = None;
        }
        drop(b);
        if (first && n > 0) || ack {
            self.first.notify_one();
        }
        if !mirror || copied || drained {
            self.consumed.notify_one();
        }
    }
}

pub struct Output {
    playback: Playback,
    devices: Option<Arc<Devices>>,
    notice: Box<dyn Fn(String) + Send>,
}

impl Output {
    pub fn open(
        playback: Playback,
        own: &str,
        stream: &str,
        notice: impl Fn(String) + Send + 'static,
    ) -> Result<Self> {
        playback.buffers.lock().broadcast_stream = !stream.is_empty();
        let devices = Devices::open(&playback, own, stream, &notice)?;
        Ok(Self {
            playback,
            devices: Some(devices),
            notice: Box::new(notice),
        })
    }

    fn check(&self) -> Result<()> {
        let warning = {
            let mut buf = self.playback.buffers.lock();
            if buf.stream_required {
                if let Some(error) = &buf.warning {
                    bail!(StreamUnavailable(error.clone()));
                }
                if buf.frames - buf.stream_position > 2 * RATE as u64 {
                    bail!(StreamUnavailable(
                        crate::i18n::text(
                            "Устройство на стрим перестало принимать звук",
                            "The stream output stopped accepting audio"
                        )
                        .into()
                    ));
                }
            }
            if let Some(e) = &buf.failure {
                bail!(crate::tr!(
                    "Устройство вывода: {e}",
                    "Audio output error: {e}"
                ));
            }
            buf.warning.take()
        };
        if let Some(text) = warning {
            (self.notice)(text);
        }
        Ok(())
    }

    async fn wait(&mut self) -> Result<()> {
        time::timeout(Duration::from_secs(25), self.playback.consumed.notified())
            .await
            .context(crate::i18n::text(
                "Устройство вывода не забирает звук",
                "The output device is not accepting audio",
            ))?;
        self.check()
    }

    pub async fn write(&mut self, mut pcm: &[u8]) -> Result<()> {
        self.check()?;
        while !pcm.is_empty() {
            let n = {
                let mut buf = self.playback.buffers.lock();
                if buf.fade.as_ref().is_some_and(crossfade::Fade::done) {
                    buf.fade = None;
                }
                let n = pcm.len().min(buf.limit.saturating_sub(buf.pcm.len()));
                buf.pcm.extend(&pcm[..n]);
                n
            };
            pcm = &pcm[n..];
            if !pcm.is_empty() {
                self.wait().await?;
            }
        }
        Ok(())
    }

    pub async fn finish(&mut self) -> Result<()> {
        let keep_open = self.playback.idle.is_some() && self.devices.is_some();
        self.check()?;
        while self.playback.buffers.lock().pcm.len() >= FRAME {
            self.wait().await?;
        }
        let deadline = time::Instant::now() + Duration::from_secs(2);
        loop {
            self.check()?;
            {
                let buf = self.playback.buffers.lock();
                ensure!(
                    buf.pcm.is_empty(),
                    crate::i18n::text("Неполный кадр PCM", "Incomplete PCM frame")
                );
                let mirror_done = if buf.bridge.is_some() {
                    buf.stream_position == buf.frames
                } else {
                    buf.mirror
                        .as_ref()
                        .map_or(!buf.stream_required, VecDeque::is_empty)
                };
                // Reused devices keep playing already-submitted frames during
                // the handoff. A one-shot output must wait before closing.
                if mirror_done && (keep_open || buf.pending == [None; 2]) {
                    return Ok(());
                }
                if time::Instant::now() >= deadline {
                    ensure!(
                        buf.pending[0].is_none(),
                        crate::i18n::text(
                            "Устройство вывода не приняло конец трека",
                            "The output device did not receive the end of the track"
                        )
                    );
                    let message = crate::i18n::text(
                        "Устройство на стрим не приняло конец трека",
                        "The stream output did not receive the end of the track",
                    )
                    .to_owned();
                    if buf.stream_required {
                        bail!(StreamUnavailable(message));
                    }
                    drop(buf);
                    (self.notice)(message);
                    return Ok(());
                }
            }
            let _ = time::timeout_at(deadline, self.playback.consumed.notified()).await;
        }
    }
}

impl Drop for Output {
    fn drop(&mut self) {
        if let Some(devices) = self.devices.take() {
            devices.release(&self.playback);
        }
        let mut buf = self.playback.buffers.lock();
        buf.pcm.clear();
        buf.mirror = None;
        buf.bridge = None;
        buf.reconnect_bridge = false;
        buf.last_frame = None;
        buf.tail.clear();
    }
}

#[cfg(test)]
mod latency;

#[cfg(test)]
mod tests {
    use super::*;

    fn silent() -> (Playback, Output) {
        let playback = Playback::new();
        let output = Output {
            playback: playback.clone(),
            devices: None,
            notice: Box::new(|message| panic!("{message}")),
        };
        (playback, output)
    }

    impl Playback {
        // Drive the real callback with 10 ms of source audio and no device.
        pub(crate) fn airtime_block(&self, mirror: bool) {
            if !mirror {
                self.buffers.lock().pcm.extend([1; FRAME * 441]);
            }
            self.render_output(
                &mut [0; 882],
                mirror,
                OutputStreamTimestamp {
                    callback: StreamInstant::from_millis(0),
                    playback: StreamInstant::from_millis(10),
                },
            );
        }

        // Feed 10 ms output callbacks and let the stream device lag independently.
        pub(crate) async fn test_mirror(&self, seconds: usize, mirror_every: usize) {
            self.require_stream();
            self.buffers.lock().mirror = Some(VecDeque::new());
            let mut out = Output {
                playback: self.clone(),
                devices: None,
                notice: Box::new(|message| panic!("{message}")),
            };
            const FRAMES: usize = RATE / 100;
            let mut mirror = vec![0; MAX_LAG * 2];
            for n in 1..=seconds * 100 {
                out.write(&[1; FRAMES * FRAME]).await.unwrap();
                self.buffers.lock().render(&mut [0; FRAMES * 2]);
                if n % mirror_every == 0 {
                    self.buffers.lock().render_mirror(&mut mirror);
                }
            }
            out.finish().await.unwrap();
        }
    }

    #[test]
    fn airtime_uses_the_unmuted_broadcast_output_only() {
        let p = Playback::new();
        p.volume(0., 1.);
        p.airtime_block(false);
        assert_eq!(p.audible_seconds(), 0.);
        p.volume(1., 0.);
        p.airtime_block(false);
        assert_eq!(p.audible_seconds(), 0.01);
        let p = p.successor();
        p.buffers.lock().broadcast_stream = true;
        p.buffers.lock().mirror = Some(VecDeque::new());
        p.airtime_block(false);
        assert_eq!(p.audible_seconds(), 0.);
        p.airtime_block(true);
        p.airtime_block(true);
        assert_eq!(p.audible_seconds(), 0.01);
        p.volume(1., 0.);
        p.airtime_block(false);
        p.airtime_block(true);
        assert_eq!(p.audible_seconds(), 0.01);
    }

    #[test]
    fn normalization_limits_gain_and_protects_peaks() {
        assert_eq!(loudness_gain(-8., 0.), -6.);
        assert_eq!(loudness_gain(-24., -3.), 6.);
        assert_eq!(loudness_gain(-15.9, 0.5), 1.9);
        assert_eq!(loudness_gain(-40., -30.), 12.);
        assert_eq!(filter(0.01), None);
        assert_eq!(filter(-6.).unwrap(), "volume=-6.00dB");
        assert!(
            filter(12.)
                .unwrap()
                .contains("alimiter=limit=0.891:level=false")
        );
    }

    #[tokio::test]
    async fn split_frame_and_underrun_do_not_advance_the_clock() {
        let (p, mut output) = silent();
        p.volume(0.5, 0.25);
        p.buffers.lock().mirror = Some(VecDeque::new());
        let mut out = [123; 4];
        output.write(&[232, 3, 24]).await.unwrap();
        p.buffers.lock().render(&mut out);
        assert_eq!(out, [0; 4]);
        assert!(!p.live());
        assert_eq!(p.played(), 0.0);
        output.write(&[252]).await.unwrap();
        p.buffers.lock().render(&mut out);
        assert_eq!(out, [500, -500, 0, 0]);
        assert!(p.live());
        p.buffers.lock().render_mirror(&mut out);
        assert_eq!(out, [250, -250, 0, 0]);
        p.buffers.lock().render(&mut out);
        assert_eq!(out, [0; 4]);
        assert_eq!(p.played(), 1.0 / RATE as f64);
        drop(output);
        assert!(!p.live());
    }

    #[tokio::test]
    async fn backpressure_and_cancel_preserve_rendered_position() {
        let (p, mut output) = silent();
        output.write(&vec![1; CAPACITY]).await.unwrap();
        assert!(
            time::timeout(Duration::from_millis(5), output.write(&[2; FRAME]))
                .await
                .is_err()
        );
        assert_eq!(p.played(), 0.);
        p.buffers.lock().render(&mut [0; 2]);
        output.write(&[2; FRAME]).await.unwrap();
        drop(output);
        assert_eq!(p.played(), 1.0 / RATE as f64);
        assert!(p.buffers.lock().pcm.is_empty());
    }

    #[tokio::test]
    async fn drifting_mirror_does_not_drop_primary_frames() {
        let (p, mut output) = silent();
        p.require_stream();
        p.buffers.lock().mirror = Some(VecDeque::new());
        let count = MAX_LAG + 1;
        output.write(&vec![1; count * FRAME]).await.unwrap();
        p.buffers.lock().render(&mut vec![0; count * 2]);
        assert_eq!(p.played(), count as f64 / RATE as f64);
        assert_eq!(p.buffers.lock().mirror.as_ref().unwrap().len(), KEEP + 1);
        assert_eq!(p.resume_position(), 0.);
        p.buffers.lock().render_mirror(&mut [0; 2]);
        assert_eq!(p.resume_position(), (count - KEEP) as f64 / RATE as f64);
        assert_eq!(p.heard(), 1. / RATE as f64);
        p.buffers.lock().render_mirror(&mut [0; KEEP * 2]);
        assert_eq!(p.resume_position(), p.played());
        assert_eq!(p.heard(), (KEEP + 1) as f64 / RATE as f64);
    }

    #[tokio::test]
    async fn drain_requires_both_device_clocks_to_pass_the_last_frame() {
        let (p, mut output) = silent();
        p.require_stream();
        p.buffers.lock().mirror = Some(VecDeque::new());
        let render = |mirror, callback, playback| {
            p.render_output(
                &mut [0; 882],
                mirror,
                OutputStreamTimestamp {
                    callback: StreamInstant::from_millis(callback),
                    playback: StreamInstant::from_millis(playback),
                },
            );
        };
        output.write(&[0; FRAME * 441]).await.unwrap();
        render(false, 0, 10);
        let mut started = std::pin::pin!(p.first_output());
        assert!(futures_util::poll!(&mut started).is_pending());
        let mut finish = std::pin::pin!(output.finish());
        render(false, 20, 30);
        assert!(futures_util::poll!(&mut finish).is_pending());
        render(true, 100, 140);
        started.await;
        p.first_output().await;
        render(true, 149, 189);
        assert!(futures_util::poll!(&mut finish).is_pending());
        render(true, 150, 190);
        assert!(matches!(
            futures_util::poll!(&mut finish),
            std::task::Poll::Ready(Ok(()))
        ));
    }

    #[tokio::test]
    async fn widget_reads_stereo_before_volume_and_discards_old_frames() {
        let (p, mut output) = silent();
        p.volume(0., 0.);
        assert!(p.levels().is_empty());
        let pcm: Vec<_> = (0..WINDOW)
            .flat_map(|i| {
                let v = (16384. * (std::f32::consts::TAU * 1000. * i as f32 / RATE as f32).sin())
                    as i16;
                [v, -v].into_iter().flat_map(i16::to_le_bytes)
            })
            .collect();
        output.write(&pcm).await.unwrap();
        let mut muted = [0; WINDOW * 2];
        p.buffers.lock().render(&mut muted[..WINDOW]);
        assert!(p.levels().is_empty(), "partial FFT after seek");
        p.buffers.lock().render(&mut muted[WINDOW..]);
        assert!(muted.iter().all(|v| *v == 0));
        assert!((p.levels()[2] + 9.).abs() < 0.2);
        output.write(&vec![0; WINDOW * FRAME]).await.unwrap();
        p.buffers.lock().render(&mut muted[..200]);
        p.buffers.lock().render(&mut muted[200..]);
        assert_eq!(p.levels(), [-120.; 7]);
        drop(output);
        assert!(p.levels().is_empty());
    }

    #[tokio::test]
    async fn order_counts_only_stream_frames_and_fails_if_cable_stops() {
        let (p, mut output) = silent();
        p.require_stream();
        p.buffers.lock().mirror = Some(VecDeque::new());
        output.write(&[1; 2 * FRAME]).await.unwrap();
        p.buffers.lock().render(&mut [0; 4]);
        assert_eq!(p.heard(), 0.);
        p.buffers.lock().render_mirror(&mut [0; 2]);
        assert_eq!(p.heard(), 1. / RATE as f64);
        p.buffers.lock().warning = Some("выход отключён".into());
        assert!(output.finish().await.unwrap_err().is::<StreamUnavailable>());
    }

    #[tokio::test]
    async fn disconnected_device_is_an_error_not_an_end_of_track() {
        let (p, mut output) = silent();
        output.write(&[1; FRAME]).await.unwrap();
        p.buffers.lock().failure = Some("отключено".into());
        assert!(output.finish().await.is_err());
        assert_eq!(p.played(), 0.);
    }

    #[tokio::test]
    #[ignore = "Требуется устройство вывода, играет тишину"]
    async fn hardware_silence() {
        let p = Playback::new();
        let side = devices().into_iter().next().unwrap();
        let mut output = Output::open(p.clone(), "", &side, |e| panic!("{e}")).unwrap();
        let worker = tokio::spawn(async move {
            output.write(&vec![0; FRAME * RATE / 2]).await.unwrap();
            output.finish().await.unwrap();
        });
        time::timeout(Duration::from_secs(5), worker)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(p.played(), 0.5);
    }
}
