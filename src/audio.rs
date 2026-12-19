//! Вывод PCM 44,1 кГц, s16le, стерео. Темп и позицию задаёт устройство «себе».
use anyhow::{Context, Result, bail, ensure};
use cpal::{
    Device, ErrorKind, OutputStreamTimestamp, Stream, StreamConfig, StreamInstant,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use parking_lot::Mutex;
use std::{
    collections::VecDeque,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::{sync::Notify, time};

const RATE: usize = 44_100;
const FRAME: usize = 4;
const CAPACITY: usize = 2 * RATE * FRAME;
const MAX_LAG: usize = RATE / 4;
const KEEP: usize = RATE / 10;
const WINDOW: usize = 2048;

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
        return host
            .default_output_device()
            .context("Нет устройства вывода");
    }
    host.output_devices()?
        .find(|d| d.description().is_ok_and(|desc| desc.name() == name))
        .with_context(|| format!("Устройство «{name}» не найдено"))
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
    mirror: Option<VecDeque<[i16; 2]>>,
    tail: VecDeque<i32>,
    frames: u64,
    stream_required: bool,
    stream_frames: u64,
    stream_position: u64,
    // Each CPAL stream has its own clock. Wait for a later callback on the
    // same device to cross the playback timestamp of its final source frame.
    pending: [Option<StreamInstant>; 2],
    last_frame: Option<Instant>,
    volume: [f32; 2],
    failure: Option<String>,
    warning: Option<String>,
}

impl Default for Buffers {
    fn default() -> Self {
        Self {
            pcm: VecDeque::with_capacity(CAPACITY),
            mirror: None,
            tail: VecDeque::with_capacity(WINDOW),
            frames: 0,
            stream_required: false,
            stream_frames: 0,
            stream_position: 0,
            pending: [None; 2],
            last_frame: None,
            volume: [0.5, 0.7],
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
        let mut bytes = self.pcm.drain(..n * FRAME);
        let mut next = || i16::from_le_bytes([bytes.next().unwrap(), bytes.next().unwrap()]);
        for pair in out[..n * 2].as_chunks_mut::<2>().0 {
            let frame = [next(), next()];
            if self.tail.len() == WINDOW {
                self.tail.pop_front();
            }
            self.tail
                .push_back(i32::from(frame[0]) + i32::from(frame[1]));
            if let Some(copy) = &mut self.mirror {
                if copy.len() == MAX_LAG {
                    copy.drain(..MAX_LAG - KEEP);
                }
                copy.push_back(frame);
            }
            *pair = scale(frame, self.volume[0]);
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
                self.stream_frames += n as u64;
                // The queue is a contiguous suffix, even after dropping lag.
                // A dropped frame advances the source cursor, never points.
                self.stream_position = self.frames - (copy.len() - n) as u64;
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
}

impl Playback {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn played(&self) -> f64 {
        self.buffers.lock().frames as f64 / RATE as f64
    }

    pub fn require_stream(&self) {
        self.buffers.lock().stream_required = true;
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
        let samples = {
            let buf = self.buffers.lock();
            if buf.tail.len() != WINDOW {
                return vec![];
            }
            std::array::from_fn(|i| f64::from(buf.tail[i]))
        };
        bands(samples)
    }

    fn render_output(&self, out: &mut [i16], mirror: bool, timestamp: OutputStreamTimestamp) {
        let mut b = self.buffers.lock();
        let first = mirror == b.stream_required
            && if mirror {
                b.stream_frames == 0
            } else {
                b.frames == 0
            };
        let n = if mirror {
            b.render_mirror(out)
        } else {
            b.render(out)
        };
        let end = &mut b.pending[usize::from(mirror)];
        let drained = n == 0 && end.is_some_and(|t| timestamp.callback >= t);
        if n > 0 {
            *end = Some(timestamp.playback + Duration::from_secs_f64(n as f64 / RATE as f64));
        } else if drained {
            *end = None;
        }
        drop(b);
        if first && n > 0 {
            self.first.notify_one();
        }
        if !mirror || drained {
            self.consumed.notify_one();
        }
    }

    fn start(&self, device: Device, mirror: bool) -> Result<Stream> {
        // WASAPI в общем режиме сам пересчитывает частоту под устройство.
        let config = StreamConfig {
            channels: 2,
            sample_rate: RATE as u32,
            buffer_size: cpal::BufferSize::Default,
        };
        let output = self.clone();
        let errors = self.clone();
        let stream = device.build_output_stream(
            config,
            move |out: &mut [i16], info| {
                output.render_output(out, mirror, info.timestamp());
            },
            move |e| {
                if matches!(
                    e.kind(),
                    ErrorKind::Xrun | ErrorKind::RealtimeDenied | ErrorKind::DeviceChanged
                ) {
                    return;
                }
                let mut buf = errors.buffers.lock();
                if mirror {
                    buf.mirror = None;
                    buf.pending[1] = None;
                    buf.warning = Some(format!("Устройство на стрим отключилось: {e}"));
                } else {
                    buf.failure = Some(e.to_string());
                }
                errors.consumed.notify_one();
            },
            None,
        )?;
        stream.play()?;
        Ok(stream)
    }
}

// Те же пять полос Хаара и шкала в дБ, на которые настроена анимация OBS.
fn bands(mut x: [f64; WINDOW]) -> Vec<f32> {
    let mut energy = [0.0; 9];
    let mut n = WINDOW;
    for level in &mut energy[..8] {
        n /= 2;
        for i in 0..n {
            let (a, b) = (x[2 * i], x[2 * i + 1]);
            *level += ((a - b) / 2.0).powi(2);
            x[i] = (a + b) / 2.0;
        }
        *level /= n as f64;
    }
    energy[8] = x[..n].iter().map(|s| (s / 2.0).powi(2)).sum::<f64>() / n as f64;
    let e = energy;
    [e[7] + e[8], e[5] + e[6], e[4], e[2] + e[3], e[1]]
        .map(|v| ((100.0 * (v / 32768.0_f64.powi(2) + 1e-12).log10()).round() / 10.0) as f32)
        .to_vec()
}

pub struct Output {
    playback: Playback,
    _streams: Vec<Stream>,
    notice: Box<dyn Fn(String) + Send>,
}

impl Output {
    pub fn open(
        playback: Playback,
        own: &str,
        stream: &str,
        notice: impl Fn(String) + Send + 'static,
    ) -> Result<Self> {
        let main = match device(own) {
            Ok(d) => d,
            Err(e) if !own.is_empty() => {
                notice(format!("{e}, использую системное"));
                device("")?
            }
            Err(e) => return Err(e),
        };
        let mut streams = vec![playback.start(main, false)?];
        if !stream.is_empty() {
            playback.buffers.lock().mirror = Some(VecDeque::with_capacity(MAX_LAG));
            match device(stream).and_then(|d| playback.start(d, true)) {
                Ok(s) => streams.push(s),
                Err(e) => {
                    playback.buffers.lock().mirror = None;
                    if playback.buffers.lock().stream_required {
                        bail!(StreamUnavailable(format!("Нет звука на стрим: {e}")));
                    }
                    notice(format!("Нет звука на стрим: {e}"));
                }
            }
        }
        Ok(Self {
            playback,
            _streams: streams,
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
                        "Устройство на стрим перестало принимать звук".into()
                    ));
                }
            }
            if let Some(e) = &buf.failure {
                bail!("Устройство вывода: {e}");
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
            .context("Устройство вывода не забирает звук")?;
        self.check()
    }

    pub async fn write(&mut self, mut pcm: &[u8]) -> Result<()> {
        self.check()?;
        while !pcm.is_empty() {
            let n = {
                let mut buf = self.playback.buffers.lock();
                let n = pcm.len().min(CAPACITY - buf.pcm.len());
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
        self.check()?;
        while self.playback.buffers.lock().pcm.len() >= FRAME {
            self.wait().await?;
        }
        let deadline = time::Instant::now() + Duration::from_secs(2);
        loop {
            self.check()?;
            {
                let buf = self.playback.buffers.lock();
                ensure!(buf.pcm.is_empty(), "Неполный кадр PCM");
                let mirror_done = buf
                    .mirror
                    .as_ref()
                    .map_or(!buf.stream_required, VecDeque::is_empty);
                if mirror_done && buf.pending == [None; 2] {
                    return Ok(());
                }
                if time::Instant::now() >= deadline {
                    ensure!(
                        buf.pending[0].is_none(),
                        "Устройство вывода не приняло конец трека"
                    );
                    let message = "Устройство на стрим не приняло конец трека".to_owned();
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
        let mut buf = self.playback.buffers.lock();
        buf.pcm.clear();
        buf.mirror = None;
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
            _streams: vec![],
            notice: Box::new(|message| panic!("{message}")),
        };
        (playback, output)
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
    async fn five_bands_match_original_widget_input_before_volume() {
        let (p, mut output) = silent();
        p.volume(0., 0.);
        assert!(p.levels().is_empty());
        let pcm: Vec<_> = (0..WINDOW * 2)
            .flat_map(|i| ((((i * 7919) % 65536) as i32 - 32768) as i16).to_le_bytes())
            .collect();
        output.write(&pcm).await.unwrap();
        p.buffers.lock().render(&mut [0; WINDOW * 2]);
        assert_eq!(p.levels(), [-44.4, -27.6, -27.3, -17.1, -3.8]);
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
        p.buffers.lock().warning = Some("кабель отключён".into());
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
