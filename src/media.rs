//! FFmpeg processes and the session audio cache.
use crate::{
    audio::{self, Output, Playback},
    music::{self, Stream, Track, string},
    store,
};
use anyhow::{Context, Result, bail, ensure};
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, Weak},
    time::Duration,
};
use tempfile::TempPath;
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWriteExt, BufReader},
    process::{Child, Command},
    sync::{OwnedSemaphorePermit, Semaphore, SemaphorePermit, watch},
    time::timeout,
};

fn ffmpeg() -> Command {
    let mut cmd = music::command("ffmpeg");
    cmd.args(["-nostdin", "-hide_banner", "-loglevel", "error", "-nostats"]);
    cmd
}

// Retry a dropped seekable HTTP response at the next byte. Never rewind
// streamed inputs, retry normal EOF, or loop on an HTTP error such as 403.
pub(crate) fn reconnect(cmd: &mut Command) {
    cmd.args(["-reconnect", "1", "-reconnect_delay_max", "1"]);
}

fn remote(cmd: &mut Command, stream: &Stream, proxy: &str, seek: f64) {
    cmd.args([
        "-protocol_whitelist",
        "http,https,tls,tcp,crypto,hls,httpproxy",
        "-rw_timeout",
        "15000000",
    ]);
    if !stream.headers.is_empty() {
        cmd.args(["-headers", &stream.headers]);
    }
    if !proxy.is_empty() {
        cmd.args(["-http_proxy", proxy]);
    }
    if seek > 0. {
        cmd.arg("-ss").arg(format!("{seek:.6}"));
    }
    cmd.args(["-i", &stream.url]);
}

pub fn clip(track: &Track, seek: f64, auto: bool) -> Option<Child> {
    let mut cmd = ffmpeg();
    if auto {
        // The keyframe preroll and MP4 fragments consume part of this burst.
        // Keep several seconds in reserve for network stalls, then pace reads
        // so the motion probe does not download a whole static music video.
        cmd.args([
            "-readrate",
            "1",
            "-readrate_initial_burst",
            "8",
            "-readrate_catchup",
            "1.5",
        ]);
    }
    remote(&mut cmd, track.video.as_ref()?, &track.proxy, seek);
    // Keep the preroll from the preceding keyframe for decoding, but mark
    // the requested instant as time zero in the MP4 edit list. The muxer
    // needs the first packet timestamps before writing the movie header.
    cmd.args([
        "-frag_duration",
        "400000",
        "-flush_packets",
        "1",
        "-use_editlist",
        "1",
        "-avoid_negative_ts",
        "disabled",
        "-an",
        "-sn",
        "-c:v",
        "copy",
        "-f",
        "mp4",
        "-movflags",
        "frag_keyframe+empty_moov+default_base_moof+delay_moov",
        "pipe:1",
    ])
    .stdout(Stdio::piped())
    .stderr(Stdio::null())
    .spawn()
    .ok()
}

// FFmpeg logs these diagnostics even after an exact byte-range resume.
// A demuxer/decoder error, an unknown duration or missing audio still fails.
fn transfer_warning(line: &str) -> bool {
    let line = line.trim();
    (line.starts_with("[http") && line.contains("] Stream ends prematurely at "))
        || (line.starts_with("[tls ")
            && (line.ends_with("Error in the pull function.")
                || line.ends_with("IO error: End of file")))
}

// Some CDNs close cleanly, and FFmpeg can report success on a short file.
// Allow for encoder delay, imprecise container timestamps and rounded metadata.
fn validate(success: bool, errors: &str, start: f64, seconds: f64, duration: f64) -> Result<()> {
    if !success || !errors.is_empty() {
        ensure!(
            success
                && duration > 0.
                && (start + seconds - duration).abs() <= 1.
                && errors.lines().all(transfer_warning),
            crate::tr!("ошибка FFmpeg: {errors}", "FFmpeg error: {errors}")
        );
    }
    ensure!(
        seconds > 0.,
        crate::i18n::text("площадка не отдала звук", "the source returned no audio")
    );
    check_duration(start + seconds, duration)
}

#[derive(Debug)]
struct ShortRecording {
    end: f64,
    duration: f64,
}

impl std::fmt::Display for ShortRecording {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&crate::tr!(
            "обрыв на {:.2} из {:.2} с",
            "audio cut out at {:.2} of {:.2} s",
            self.end,
            self.duration
        ))
    }
}

impl std::error::Error for ShortRecording {}

pub fn check_duration(end: f64, duration: f64) -> Result<()> {
    // A tiny but syntactically valid response is a common failure mode. Only
    // trust such short audio if the catalogue actually described a short track.
    ensure!(
        duration > 0. || end >= 3.,
        crate::tr!(
            "вместо трека получено {end:.2} с звука без подтверждённой длительности",
            "received only {end:.2} s of audio with no confirmed track duration"
        )
    );
    let tolerance = (duration * 0.02).clamp(0.35, 2.);
    ensure!(
        duration <= 0. || end + tolerance >= duration,
        ShortRecording { end, duration }
    );
    Ok(())
}

#[derive(Clone)]
pub struct Source {
    pub track: Arc<Track>,
    pub local: Option<Arc<CacheFile>>,
    pub gain: f64,
    pub expected: f64,
}

// Keep the same decoder (and its first bytes) through an automatic handoff.
// Dropping a superseded preparation closes the pipe and kills FFmpeg.
pub struct Prepared {
    child: Child,
    errors: tokio::task::JoinHandle<Result<String>>,
    bytes: Vec<u8>,
    seek: f64,
    expected: f64,
    _local: Option<Arc<CacheFile>>,
    claim: Option<Arc<str>>,
}

async fn diagnostics(pipe: impl AsyncRead + Unpin) -> Result<String> {
    decoder_errors(BufReader::new(pipe).lines(), |_| true).await
}

// Drain the entire pipe. A repaired transfer can leave many warnings before
// a real decode failure. Keep one of each for validation and recovery.
pub(crate) async fn decoder_errors(
    mut lines: tokio::io::Lines<BufReader<impl AsyncRead + Unpin>>,
    is_error: fn(&str) -> bool,
) -> Result<String> {
    let mut warning = String::new();
    let mut fatal = String::new();
    while let Some(line) = lines.next_line().await? {
        if line.trim().is_empty() || !is_error(&line) {
            continue;
        }
        let sample = if transfer_warning(&line) {
            &mut warning
        } else {
            &mut fatal
        };
        if sample.is_empty() {
            *sample = music::sanitize(&line);
        }
    }
    Ok(format!("{warning}\n{fatal}").trim().to_owned())
}

fn fast_probe(url: &str) -> bool {
    url::Url::parse(url).is_ok_and(|url| {
        let path = url.path().to_ascii_lowercase();
        path.ends_with(".wav") || path.ends_with(".mp3")
    })
}

impl Source {
    fn input(&self, cmd: &mut Command, stream: &Stream, seek: f64, fast: bool) {
        if let Some(path) = &self.local {
            cmd.args(["-protocol_whitelist", "file"]);
            if seek > 0. {
                cmd.arg("-ss").arg(format!("{seek:.6}"));
            }
            cmd.arg("-i").arg(&path.path);
        } else {
            if fast {
                cmd.args(["-probesize", "32768", "-analyzeduration", "100000"]);
                if url::Url::parse(&stream.url)
                    .is_ok_and(|url| url.path().to_ascii_lowercase().ends_with(".wav"))
                {
                    cmd.args(["-seekable", "0"]);
                }
            }
            reconnect(cmd);
            music::direct::restrict(cmd, &self.track);
            remote(cmd, stream, &self.track.proxy, seek);
        }
    }

    // Keep analysis off the playback decoder. This shares its file handles,
    // proxy route, allowed protocols and direct-input restrictions.
    pub(crate) async fn analysis_window(
        &self,
        cache: &Cache,
        seek: f64,
        seconds: u32,
    ) -> Result<Vec<u8>> {
        ensure!(seek.is_finite() && seek >= 0. && (1..=48).contains(&seconds));
        let _slot = cache.analysis_slot().await;
        let mut cmd = ffmpeg();
        cmd.args(["-filter_threads", "1", "-threads", "1"]);
        self.input(&mut cmd, &self.track.audio, seek, false);
        let (channels, rate) = (1, 8000);
        let mut child = cmd
            .args(["-vn", "-sn", "-dn", "-t"])
            .arg(seconds.to_string())
            .arg("-ac")
            .arg(channels.to_string())
            .arg("-ar")
            .arg(rate.to_string())
            .args(["-f", "s16le", "pipe:1"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let limit = seconds as usize * rate * channels * 2;
        let mut bytes = Vec::with_capacity(limit + 1);
        child
            .stdout
            .take()
            .unwrap()
            .take(limit as u64 + 1)
            .read_to_end(&mut bytes)
            .await?;
        ensure!(bytes.len() <= limit && child.wait().await?.success());
        Ok(bytes)
    }

    fn decoder(&self, stream: &Stream, seek: f64, fast: bool) -> Result<Child> {
        let mut cmd = ffmpeg();
        // Each parked decoder otherwise keeps a per-core worker pool for
        // simple stereo conversion, volume and limiting.
        cmd.args(["-filter_threads", "1"]);
        self.input(&mut cmd, stream, seek, fast);
        cmd.arg("-vn");
        if let Some(filter) = audio::filter(self.gain) {
            cmd.args(["-af", &filter]);
        }
        cmd.args(["-f", "s16le", "-ac", "2", "-ar", "44100", "pipe:1"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context(crate::i18n::text(
                "не удалось запустить FFmpeg",
                "could not start FFmpeg",
            ))
    }

    pub async fn prepare(&self, seek: f64) -> Result<Prepared> {
        if self.local.is_none()
            && seek == 0.
            && self.gain == 0.
            && let Some(start) = &self.track.initial
            && let Some(pcm) = start.take()
        {
            return Ok(pcm);
        }
        if self.local.is_some() {
            return self.open_stream(&self.track.audio, seek).await;
        }
        self.track
            .fastest(|stream| self.open_stream(stream, seek))
            .await
    }

    async fn open_stream(&self, stream: &Stream, seek: f64) -> Result<Prepared> {
        let mut fast = self.local.is_none() && seek == 0. && fast_probe(&stream.url);
        loop {
            let mut child = self.decoder(stream, seek, fast)?;
            let errors = tokio::spawn(diagnostics(child.stderr.take().unwrap()));
            let mut bytes = Vec::with_capacity(16384);
            let stdout = child.stdout.as_mut().unwrap();
            while bytes.len() < 4 {
                if timeout(Duration::from_secs(22), stdout.read_buf(&mut bytes))
                    .await
                    .context(crate::i18n::text(
                        "нет данных от FFmpeg",
                        "no data from FFmpeg",
                    ))??
                    == 0
                {
                    break;
                }
            }
            if bytes.len() >= 4 {
                return Ok(Prepared {
                    child,
                    errors,
                    bytes,
                    seek,
                    expected: self.expected,
                    _local: self.local.clone(),
                    claim: None,
                });
            }
            timeout(Duration::from_secs(5), child.wait()).await??;
            let error = errors.await??;
            // An extension can lie. Retry a failed probe once with FFmpeg's
            // normal analysis before committing to an output or reporting EOF.
            if fast
                && !error.contains("HTTP error")
                && !error.contains("Server returned")
                && !error.contains("Connection")
                && !music::connection_lost(&anyhow::anyhow!("{error}"))
            {
                fast = false;
                continue;
            }
            if self.local.is_none() && stream.url.contains("googlevideo.com") {
                return Err(anyhow::anyhow!("{error}")).context(
                    crate::i18n::text(
                        "YouTube не отдаёт звук. Проверьте, что googlevideo.com и youtube.com идут через один маршрут или VPN",
                        "YouTube returned no audio. Make sure googlevideo.com and youtube.com use the same network route or VPN",
                    )
                );
            }
            ensure!(
                error.is_empty(),
                crate::tr!("ошибка FFmpeg: {error}", "FFmpeg error: {error}")
            );
            bail!(crate::i18n::text(
                "площадка не отдала звук",
                "the source returned no audio"
            ));
        }
    }
}

pub struct Backup<'a> {
    pub cache: &'a Cache,
    pub key: &'a str,
    pub gain: f64,
    pub probed: std::sync::OnceLock<Option<f64>>,
}

impl Backup<'_> {
    // Catalogue metadata takes precedence over a later, possibly short copy.
    pub fn duration(&self) -> f64 {
        self.probed
            .get()
            .copied()
            .flatten()
            .or_else(|| self.cache.file(self.key).map(|copy| copy.seconds))
            .unwrap_or_default()
    }

    async fn resume(&self, position: f64, expected: f64) -> Result<Prepared> {
        let copy = self.cache.wait_for_file(self.key).await;
        self.open(copy, position, expected).await
    }

    async fn open(&self, copy: Cached, position: f64, expected: f64) -> Result<Prepared> {
        let duration = if expected > 0. {
            expected
        } else {
            self.duration()
        };
        if let Err(err) = check_duration(copy.seconds, duration) {
            self.cache.invalidate(self.key);
            return Err(err);
        }
        ensure!(
            copy.seconds > position,
            crate::i18n::text(
                "в кэше нет продолжения",
                "the rest of the track is not cached"
            )
        );
        Source {
            track: copy.track,
            local: Some(copy.path),
            gain: self.gain,
            expected: copy.seconds,
        }
        .prepare(position)
        .await
    }
}

impl Prepared {
    // Read a bounded prefix without detaching the decoder. At EOF leave
    // the status and diagnostics for the normal playback validation.
    pub(crate) async fn mix_window(&mut self, seconds: u32) -> Option<&[u8]> {
        let target = audio::pcm_bytes(f64::from(seconds));
        let pipe = self.child.stdout.as_mut()?;
        pipe.take(target.checked_sub(self.bytes.len())? as u64)
            .read_to_end(&mut self.bytes)
            .await
            .ok()?;
        Some(&self.bytes)
    }

    // Keep reading the existing standby decoder. On a slow source the
    // outgoing track wins the race and this entire preparation is dropped.
    pub(crate) async fn head(&mut self, seconds: f64, intro: f64) -> Option<&[u8]> {
        let target = audio::crossfade::head_bytes(seconds);
        // A six-second partial window can be entirely inside a marked
        // lead-in. Read through the proposed cue before making the rest
        // optional. The outgoing device clock can still cancel this wait.
        let enough = audio::crossfade::head_bytes(seconds.min(5_f64.max(intro)));
        self.bytes
            .reserve_exact(target.saturating_sub(self.bytes.len()));
        while self.bytes.len() < target {
            // Extra context is optional. A remote decoder that stalls
            // after a usable intro should not cost the entire transition.
            let ready = self.bytes.len() >= enough;
            let read = self.child.stdout.as_mut()?.read_buf(&mut self.bytes);
            let count = if ready {
                match timeout(Duration::from_millis(150), read).await {
                    Ok(result) => result.ok()?,
                    Err(_) => break,
                }
            } else {
                read.await.ok()?
            };
            if count == 0 {
                return None;
            }
        }
        Some(&self.bytes)
    }

    pub(crate) fn take_head(&mut self) -> Vec<u8> {
        std::mem::replace(&mut self.bytes, Vec::with_capacity(16384))
    }

    pub(crate) fn buffered_head(&self) -> &[u8] {
        &self.bytes
    }

    // A natural EOF may keep the prepared decoder without handing its
    // head to the mixer. Advance both the buffer and the decoder clock.
    pub(crate) fn discard_intro(&mut self, bytes: usize) -> f64 {
        let (seconds, aligned) = audio::pcm_time(bytes);
        assert!(aligned && bytes < self.bytes.len());
        self.bytes.drain(..bytes);
        self.skip_intro(seconds);
        seconds
    }

    pub(crate) fn skip_intro(&mut self, seconds: f64) {
        self.seek += seconds;
    }

    // A parked remote decoder may have lost its connection. Before
    // switching away from live audio, require another block of PCM and
    // keep the bytes for playback. Never wait for a normal network timeout.
    async fn still_readable(&mut self) -> bool {
        match self.child.try_wait() {
            Ok(None) => {}
            Ok(Some(status)) => return status.success(),
            Err(_) => return false,
        }
        let Some(stdout) = self.child.stdout.as_mut() else {
            return false;
        };
        matches!(
            timeout(Duration::from_millis(20), stdout.read_buf(&mut self.bytes)).await,
            Ok(Ok(n)) if n > 0
        )
    }

    // The direct-file probe has already verified the container duration.
    // Keep reading this decoder from the exact first frame it produced.
    pub async fn from_probe(
        mut child: Child,
        errors: tokio::task::JoinHandle<Result<String>>,
        expected: f64,
    ) -> Option<Self> {
        let mut bytes = Vec::with_capacity(16384);
        let stdout = child.stdout.as_mut()?;
        while bytes.len() < 4 {
            if stdout.read_buf(&mut bytes).await.ok()? == 0 {
                return None;
            }
        }
        Some(Self {
            child,
            errors,
            bytes,
            seek: 0.,
            expected,
            _local: None,
            claim: None,
        })
    }

    async fn read_block(&mut self, end: f64) -> Result<bool> {
        self.bytes.clear();
        // A manual skip may have consumed the full analysis window on
        // the first write. Resume with the usual small pipe buffer.
        if self.bytes.capacity() > 65536 {
            self.bytes = Vec::with_capacity(16384);
        }
        let stdout = self.child.stdout.as_mut().unwrap();
        if timeout(Duration::from_secs(22), stdout.read_buf(&mut self.bytes))
            .await
            .context(crate::i18n::text(
                "нет данных от FFmpeg",
                "no data from FFmpeg",
            ))??
            > 0
        {
            return Ok(true);
        }
        let status = timeout(Duration::from_secs(5), self.child.wait()).await??;
        validate(
            status.success(),
            &(&mut self.errors).await??,
            self.seek,
            end - self.seek,
            self.expected,
        )?;
        Ok(false)
    }

    pub async fn play(
        mut self,
        playback: Playback,
        settings: &Value,
        notice: impl Fn(String) + Send + 'static,
        backup: &Backup<'_>,
        continuation: Option<(Output, usize)>,
        mut observe: impl FnMut(&[u8]),
    ) -> Result<Output> {
        // Once playback starts, a later repeat may need its own decoder.
        self.claim = None;
        let expected = self.expected;
        // A copy may have completed while a remote start was held for the
        // handoff. If the pipe is already stalled, select the file before
        // committing a single short block to the device clock.
        if continuation.is_none()
            && self._local.is_none()
            && let Some(file) = backup.cache.file(backup.key)
            && !self.still_readable().await
            && let Ok(Ok(start)) = timeout(
                Duration::from_millis(300),
                backup.open(file, self.seek, expected),
            )
            .await
        {
            self = start;
        }
        let (mut out, mut written) = match continuation {
            Some(active) => active,
            None => (
                Output::open(
                    playback.clone(),
                    string(settings, "device_self"),
                    string(settings, "device_stream"),
                    notice,
                )?,
                0,
            ),
        };
        let origin = self.seek;
        let duration = || {
            if expected > 0. {
                expected
            } else {
                backup.duration()
            }
        };
        let stream = loop {
            out.write(&self.bytes).await?;
            observe(&self.bytes);
            written += self.bytes.len();
            // The replacement starts after the last complete frame queued,
            // not after the last audible frame. Never replay the buffer.
            let (seconds, aligned) = audio::pcm_time(written);
            let end = origin + seconds;
            let remote = self._local.is_none() && aligned;
            let read = async {
                let more = self.read_block(end).await?;
                if !more {
                    check_duration(end, duration())?;
                }
                Ok::<_, anyhow::Error>(more)
            };
            let copy = tokio::select! {
                biased;
                result = read => match result {
                    Ok(true) => continue,
                    Ok(false) => break Ok(()),
                    Err(error) if remote => {
                        // Allow an in-flight download to finish while queued
                        // samples are still audible. Keep real outage handling.
                        let remaining = (seconds - playback.played()).max(0.);
                        let Ok(Ok(next)) = timeout(Duration::from_secs_f64(remaining), backup.resume(end, expected)).await else {
                            break Err(error);
                        };
                        crate::log(crate::tr!(
                            "Продолжаю из кэша с {end:.3} с: {error}",
                            "Resuming from cache at {end:.3} s: {error}"
                        ));
                        next
                    }
                    Err(error) => break Err(error),
                },
                Ok(next) = async {
                    // On the first blocks we may have less than 100 ms of
                    // audio. Leave time to open a ready file before it runs out.
                    let delay = (seconds - playback.played() - 0.15).clamp(0., 0.3);
                    tokio::time::sleep(Duration::from_secs_f64(delay)).await;
                    backup.resume(end, expected).await
                }, if remote => {
                    crate::log(crate::tr!(
                        "Поток задержался, продолжаю из кэша с {end:.3} с",
                        "Stream stalled. Resuming from cache at {end:.3} s"
                    ));
                    next
                }
            };
            self = copy;
        };
        if let Err(error) = stream {
            out.finish().await?;
            return Err(error);
        }
        // The stream and duration have passed validation, but several
        // seconds may still be queued on the device.
        Ok(out)
    }
}

const CACHE_BYTES: usize = 512 * 1024 * 1024;
const FILE_BYTES: usize = 128 * 1024 * 1024;

// Count partial downloads and files still held by a decoder after eviction.
// The allocation is released when the last owner drops the temporary file.
pub struct CacheFile {
    path: TempPath,
    bytes: OwnedSemaphorePermit,
}

impl CacheFile {
    pub(crate) fn open(&self) -> std::io::Result<std::fs::File> {
        std::fs::File::open(&self.path)
    }

    pub fn is_file(&self) -> bool {
        self.path.is_file()
    }
}

#[derive(Clone)]
pub struct Cached {
    key: String,
    pub path: Arc<CacheFile>,
    pub track: Arc<Track>,
    pub seconds: f64,
}

struct Data {
    ready: VecDeque<Cached>,
    busy: HashMap<String, tokio::task::AbortHandle>,
    gains: Value,
    next: Vec<Next>,
    decoders: HashMap<String, Standby>,
    claimed: Vec<Weak<str>>,
    openings: Arc<Semaphore>,
}

// Prepare one start per distinct recording in the bounded lookahead window.
// A short head start lets fast cache writes avoid a second remote connection.
pub struct Next {
    pub key: String,
    pub position: f64,
    pub gain: Option<f64>,
    pub remote: Option<(Arc<Track>, f64)>,
    pub draining: bool,
}

struct Standby {
    source: Source,
    seek: f64,
    created: std::time::Instant,
    promote: Option<tokio::sync::oneshot::Sender<()>>,
    task: tokio::task::JoinHandle<Result<Prepared>>,
}

impl Drop for Standby {
    fn drop(&mut self) {
        self.task.abort();
    }
}

impl Standby {
    fn spawn(source: Source, seek: f64, openings: Arc<Semaphore>, delay: Option<Duration>) -> Self {
        let (promote, start) = tokio::sync::oneshot::channel();
        Self {
            source: source.clone(),
            created: std::time::Instant::now(),
            seek,
            promote: Some(promote),
            task: tokio::spawn(async move {
                // A manual selection bypasses both the grace period for a
                // finishing download and the limit on speculative opens.
                let _opening = if let Some(delay) = delay {
                    tokio::select! {
                        biased;
                        _ = start => None,
                        slot = async {
                            tokio::time::sleep(delay).await;
                            openings.acquire().await
                        } => Some(slot?),
                    }
                } else {
                    None
                };
                source.prepare(seek).await
            }),
        }
    }

    fn check_stream(&self) -> bool {
        self.source.local.is_none() && self.created.elapsed() >= Duration::from_secs(3)
    }

    fn matches(&self, source: &Source, seek: f64) -> bool {
        self.seek == seek
            && self.source.gain == source.gain
            && self.source.expected == source.expected
            && match (&self.source.local, &source.local) {
                (Some(a), Some(b)) => Arc::ptr_eq(a, b),
                (None, None) => Arc::ptr_eq(&self.source.track, &source.track),
                _ => false,
            }
    }
}

impl Data {
    fn oldest_idle(&self) -> Option<usize> {
        self.ready
            .iter()
            .position(|c| Arc::strong_count(&c.path) == 1)
    }

    fn store_copy(&mut self, copy: Cached) {
        self.ready.retain(|entry| entry.key != copy.key);
        if self.ready.len() >= 12 {
            // Removing a pinned recording frees no space and makes a seek
            // or a repeat download another copy of a file we still hold.
            self.ready.remove(self.oldest_idle().unwrap_or(0));
        }
        self.ready.push_back(copy);
        self.prime();
    }

    fn prime(&mut self) {
        // A queue refresh can still predict the song being opened or mixed.
        // A cancelled open or discarded candidate releases its own claim.
        for key in self.claimed.iter().filter_map(Weak::upgrade) {
            self.next.retain(|n| n.key != *key);
        }
        let mut old = std::mem::take(&mut self.decoders);
        for (index, next) in self.next.iter().enumerate() {
            if self.decoders.contains_key(&next.key) {
                continue;
            }
            let (track, local, expected, seek) =
                if let Some(c) = self.ready.iter().find(|c| c.key == next.key) {
                    (
                        c.track.clone(),
                        Some(c.path.clone()),
                        c.seconds,
                        next.position.min((c.seconds - 0.5).max(0.)),
                    )
                } else if let Some((track, duration)) = &next.remote {
                    (track.clone(), None, *duration, next.position)
                } else {
                    continue;
                };
            let gain = next
                .gain
                .unwrap_or_else(|| self.gains[&next.key].as_f64().unwrap_or_default());
            let source = Source {
                track,
                local,
                gain,
                expected,
            };
            let draining = index == 0 && next.draining;
            if let Some(mut pending) = old.remove(&next.key).filter(|p| p.matches(&source, seek)) {
                if draining {
                    drop(pending.promote.take());
                }
                self.decoders.insert(next.key.clone(), pending);
                continue;
            }
            // The very next song may be selected before the first output
            // of the current one. Later slots give the file copy a longer lead.
            let delay = (!draining && source.local.is_none()).then(|| {
                let ms = if music::fallback::youtube(string(&source.track.meta, "url")) {
                    // A YouTube open can race two renditions. Give its file
                    // copy a chance first, especially farther down the list.
                    400 + index as u64 * 380
                } else if index == 0 {
                    14
                } else {
                    45 + index as u64 * 12
                };
                Duration::from_millis(ms)
            });
            let decoder = Standby::spawn(source, seek, self.openings.clone(), delay);
            self.decoders.insert(next.key.clone(), decoder);
        }
    }
}

// Keep two slots on smaller machines. Each sampling process uses one
// decoding thread and one filter thread, and playback takes no slots.
pub(crate) static ANALYSIS_SLOTS: std::sync::LazyLock<usize> = std::sync::LazyLock::new(|| {
    std::thread::available_parallelism().map_or(2, |n| (n.get() / 2).clamp(2, 4))
});

pub struct Cache {
    data: Mutex<Data>,
    slots: Semaphore,
    priority_slot: Semaphore,
    priority: watch::Sender<String>,
    downloaded: tokio::sync::Notify,
    analysis: Arc<Semaphore>,
    bytes: Arc<Semaphore>,
    gains: PathBuf,
}

impl Cache {
    pub fn new(dir: &Path) -> Arc<Self> {
        let gains = dir.join("loudness.json");
        let mut levels = store::read_json(&gains, json!({}));
        if !levels.is_object() {
            levels = json!({});
        }
        Arc::new(Self {
            data: Mutex::new(Data {
                ready: VecDeque::new(),
                busy: HashMap::new(),
                gains: levels,
                next: Vec::new(),
                decoders: HashMap::new(),
                claimed: Vec::new(),
                openings: Arc::new(Semaphore::new(2)),
            }),
            slots: Semaphore::new(music::MAX_PREFETCH),
            priority_slot: Semaphore::new(1),
            priority: watch::channel(String::new()).0,
            downloaded: tokio::sync::Notify::new(),
            analysis: Arc::new(Semaphore::new(*ANALYSIS_SLOTS)),
            bytes: Arc::new(Semaphore::new(CACHE_BYTES)),
            gains,
        })
    }

    pub fn prioritize(&self, key: String) {
        self.priority.send_if_modified(|old| {
            if *old == key {
                return false;
            }
            *old = key;
            true
        });
    }

    // The head may change while waiting for a slot. Promote its existing transfer
    // without restarting it. Prefer the reserve so the current track's backup
    // can still start while the entire lookahead is downloading.
    async fn download_slot(&self, key: &str) -> SemaphorePermit<'_> {
        let mut head = self.priority.subscribe();
        let normal = self.slots.acquire();
        tokio::pin!(normal);
        loop {
            let first = *head.borrow_and_update() == key;
            tokio::select! {
                biased;
                permit = self.priority_slot.acquire(), if first => return permit.unwrap(),
                permit = &mut normal => return permit.unwrap(),
                _ = head.changed() => {}
            }
        }
    }

    pub fn file(&self, key: &str) -> Option<Cached> {
        self.data
            .lock()
            .ready
            .iter()
            .find(|item| item.key == key)
            .cloned()
    }
    pub async fn wait_for_file(&self, key: &str) -> Cached {
        loop {
            // Register before looking under the lock so completion cannot be missed.
            let changed = self.downloaded.notified();
            if let Some(copy) = self.file(key) {
                return copy;
            }
            changed.await;
        }
    }

    // Normalization finishes after file publication. A queued transition
    // must not occupy a decoder slot while waiting for the gain pass.
    pub(crate) async fn wait_for_gain(&self, key: &str) {
        loop {
            let changed = self.downloaded.notified();
            if self.gain(key).is_some() {
                return;
            }
            changed.await;
        }
    }

    pub fn invalidate(&self, key: &str) {
        let mut d = self.data.lock();
        d.ready.retain(|item| item.key != key);
        d.prime();
    }
    pub fn has_start(&self, key: &str) -> bool {
        self.data.lock().decoders.contains_key(key)
    }

    pub fn prime(&self, next: Vec<Next>) {
        let mut d = self.data.lock();
        d.next = next;
        d.prime();
    }

    pub async fn prepare(&self, key: &str, source: &Source, seek: f64) -> Result<Prepared> {
        let claim = Arc::<str>::from(key);
        let pending = {
            let mut d = self.data.lock();
            d.claimed.retain(|k| k.strong_count() > 0);
            d.claimed.push(Arc::downgrade(&claim));
            d.next.retain(|n| n.key != key);
            d.decoders
                .remove(key)
                .filter(|p| p.matches(source, seek) && (p.task.is_finished() || !p.check_stream()))
        };
        if let Some(mut pending) = pending {
            drop(pending.promote.take());
            if let Ok(Ok(mut ready)) = (&mut pending.task).await
                && (!pending.check_stream() || ready.still_readable().await)
            {
                ready.claim = Some(claim);
                return Ok(ready);
            }
        }
        // A speculative failure is not a failed playback attempt.
        let mut ready = source.prepare(seek).await?;
        ready.claim = Some(claim);
        Ok(ready)
    }
    pub fn gain(&self, key: &str) -> Option<f64> {
        self.data.lock().gains[key].as_f64()
    }

    // Both loudness and harmonic analysis share a background decoder budget.
    // Playback and prefetch do not need this slot.
    pub(crate) async fn analysis_slot(&self) -> OwnedSemaphorePermit {
        self.analysis.clone().acquire_owned().await.unwrap()
    }

    fn reserve(&self, size: usize) -> Result<OwnedSemaphorePermit> {
        let take = || self.bytes.clone().try_acquire_many_owned(size as u32);
        if let Ok(permit) = take() {
            return Ok(permit);
        }
        let mut data = self.data.lock();
        loop {
            if let Ok(permit) = take() {
                return Ok(permit);
            }
            let index = data.oldest_idle().context(crate::i18n::text(
                "кэш занят активными треками",
                "the cache is full of tracks currently in use",
            ))?;
            data.ready.remove(index);
        }
    }

    // Drop stale work, including downloads still waiting on a semaphore.
    // Completed files remain in the session cache for repeats.
    pub fn retain_jobs(&self, wanted: &HashSet<String>) {
        let mut d = self.data.lock();
        d.next.retain(|next| wanted.contains(&next.key));
        d.decoders.retain(|key, _| wanted.contains(key));
        d.busy.retain(|key, job| {
            if !wanted.contains(key) {
                job.abort();
                return false;
            }
            !job.is_finished()
        });
    }

    async fn copy(&self, key: &str, mut track: Arc<Track>, expected: f64) -> Result<Cached> {
        let mut delays = music::PRELOAD_RETRIES.into_iter();
        let mut first = true;
        loop {
            let result = {
                let _slot = self.download_slot(key).await;
                download(self, &track, expected).await
            };
            match result {
                Ok((path, seconds)) => {
                    return Ok(Cached {
                        key: key.to_owned(),
                        track,
                        path: Arc::new(path),
                        seconds,
                    });
                }
                Err(error)
                    if (music::connection_lost(&error)
                        || (first && error.is::<ShortRecording>()))
                        && let Some(delay) = delays.next() =>
                {
                    tokio::time::sleep(Duration::from_secs(delay)).await;
                }
                Err(error)
                    if first
                        && error.to_string().contains("403 Forbidden")
                        && music::fallback::youtube(string(&track.meta, "url")) =>
                {
                    // A signed media URL can expire. Only accept a fresh URL
                    // for this exact public recording on the configured route.
                    let fresh = music::resolve(string(&track.meta, "url"), &track.proxy).await?;
                    if store::url_key(string(&fresh.meta, "url")) != key
                        || fresh.audio.url == track.audio.url
                    {
                        return Err(error);
                    }
                    track = Arc::new(fresh);
                }
                Err(error) => return Err(error),
            }
            first = false;
        }
    }

    pub fn fetch(self: &Arc<Self>, key: String, track: Arc<Track>, expected: f64, normalize: bool) {
        let mut d = self.data.lock();
        let cached = d
            .ready
            .iter()
            .find(|item| item.key == key)
            .map(|c| c.path.clone());
        let measure = normalize && d.gains[&key].is_null();
        if (cached.is_some() && !measure) || d.busy.get(&key).is_some_and(|job| !job.is_finished())
        {
            return;
        }
        let cache = self.clone();
        let job_key = key.clone();
        let job = tokio::spawn(async move {
            let path = if let Some(path) = cached {
                Some(path)
            } else {
                match timeout(Duration::from_secs(600), cache.copy(&key, track, expected))
                    .await
                    .context(crate::i18n::text(
                        "время загрузки истекло",
                        "download timed out",
                    ))
                    .and_then(|result| result)
                {
                    Ok(copy) => {
                        let path = copy.path.clone();
                        cache.data.lock().store_copy(copy);
                        cache.downloaded.notify_waiters();
                        Some(path)
                    }
                    Err(e) => {
                        crate::log(crate::tr!("Кэш: {e}", "Cache: {e}"));
                        None
                    }
                }
            };
            if !measure {
                return;
            }
            let Some(path) = path else { return };
            // Gain snapshots must still be written in order. Take all
            // slots for a single loudness pass and its asynchronous write.
            let permit = cache
                .analysis
                .clone()
                .acquire_many_owned(*ANALYSIS_SLOTS as u32)
                .await
                .unwrap();
            let Some(gain) = measure_gain(&path.path).await else {
                return;
            };
            let levels = {
                let mut d = cache.data.lock();
                let map = d.gains.as_object_mut().unwrap();
                if map.len() >= 5000
                    && let Some(old) = map.keys().next().cloned()
                {
                    map.remove(&old);
                }
                map.insert(key, json!(gain));
                d.prime();
                d.gains.clone()
            };
            cache.downloaded.notify_waiters();
            // Serialize snapshots on disk without making playback wait on file I/O.
            let gains = cache.gains.clone();
            tokio::task::spawn_blocking(move || {
                let _permit = permit;
                if let Err(e) = store::write_compact_json(&gains, &levels) {
                    crate::log(format!("loudness.json: {e}"))
                }
            })
            .await
            .ok();
        });
        d.busy.insert(job_key, job.abort_handle());
    }
}

async fn download(cache: &Cache, t: &Track, expected: f64) -> Result<(CacheFile, f64)> {
    // Never download two entire copies in parallel. Prefer the stream
    // which actually supplied PCM if the song has already started.
    let (first, other) = t.streams();
    let result = download_stream(cache, t, first, expected).await;
    if result.is_err()
        && let Some(stream) = other
    {
        return download_stream(cache, t, stream, expected).await;
    }
    result
}

// Pipe reads can be much smaller than a disk write. Fill the existing
// buffer before scheduling a file operation, including the final short tail.
async fn read_cache_block(
    audio: &mut (impl AsyncRead + Unpin),
    chunk: &mut [u8],
) -> std::io::Result<usize> {
    let mut used = 0;
    while used < chunk.len() {
        let n = audio.read(&mut chunk[used..]).await?;
        if n == 0 {
            break;
        }
        used += n;
    }
    Ok(used)
}

async fn download_stream(
    cache: &Cache,
    t: &Track,
    stream: &Stream,
    expected: f64,
) -> Result<(CacheFile, f64)> {
    let temp = tempfile::Builder::new()
        .prefix("luma-")
        .suffix(".mka")
        .tempfile()?;
    let (file, path) = temp.into_parts();
    let mut entry = CacheFile {
        path,
        bytes: cache.reserve(0)?,
    };
    let mut file = tokio::fs::File::from_std(file);
    let mut cmd = ffmpeg();
    cmd.args(["-progress", "pipe:2", "-stats_period", "5"]);
    reconnect(&mut cmd);
    music::direct::restrict(&mut cmd, t);
    remote(&mut cmd, stream, &t.proxy, 0.);
    // FFmpeg's -fs can overshoot and still return success on a partial file.
    // Reserve bytes before every write, keeping stderr drained concurrently.
    let mut child = cmd
        .args(["-vn", "-c:a", "copy", "-f", "matroska", "pipe:1"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let mut audio = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let save = async {
        let mut chunk = vec![0u8; 64 * 1024];
        loop {
            let limit = chunk.len().min(FILE_BYTES - entry.bytes.num_permits() + 1);
            let n = read_cache_block(&mut audio, &mut chunk[..limit]).await?;
            if n == 0 {
                break;
            }
            ensure!(
                entry.bytes.num_permits() + n <= FILE_BYTES,
                crate::i18n::text(
                    "файл превышает лимит кэша",
                    "file exceeds the cache size limit"
                )
            );
            entry.bytes.merge(cache.reserve(n)?);
            file.write_all(&chunk[..n]).await?;
            if n < limit {
                break;
            }
        }
        file.flush().await?;
        Ok::<_, anyhow::Error>(child.wait().await?)
    };
    let (status, (seconds, warning)) = tokio::try_join!(save, download_duration(stderr))?;
    validate(status.success(), &warning, 0., seconds, expected)?;
    Ok((entry, seconds))
}

async fn download_duration(stderr: impl AsyncRead + Unpin) -> Result<(f64, String)> {
    let mut warning = String::new();
    let mut lines = BufReader::new(stderr).lines();
    let mut seconds = 0.;
    while let Some(line) = lines.next_line().await? {
        match line.split_once('=') {
            Some(("out_time_us", micros)) => {
                seconds = micros.parse::<u64>().unwrap_or_default() as f64 / 1e6
            }
            Some((
                "bitrate" | "total_size" | "out_time_ms" | "out_time" | "dup_frames"
                | "drop_frames" | "speed" | "progress",
                _,
            )) => (),
            _ if line.trim().is_empty() => (),
            _ if transfer_warning(&line) => warning = music::sanitize(&line),
            _ => {
                let fatal = music::sanitize(&line);
                bail!(crate::tr!(
                    "ошибка FFmpeg: {}",
                    "FFmpeg error: {}",
                    format!("{warning}\n{fatal}").trim()
                ))
            }
        }
    }
    Ok((seconds, warning))
}

async fn measure_gain(path: &Path) -> Option<f64> {
    let mut cmd = music::command("ffmpeg");
    cmd.args([
        "-hide_banner",
        "-nostats",
        "-filter_threads",
        "1",
        "-protocol_whitelist",
        "file",
        "-i",
    ])
    .arg(path)
    .args([
        "-vn",
        "-af",
        "ebur128=peak=true:framelog=quiet",
        "-f",
        "null",
        "-",
    ]);
    let result = timeout(Duration::from_secs(120), cmd.output())
        .await
        .ok()?
        .ok()?;
    if !result.status.success() {
        return None;
    }
    let report = String::from_utf8_lossy(&result.stderr);
    let metric = |label: &str| {
        report.lines().rev().find_map(|l| {
            l.trim()
                .strip_prefix(label)?
                .split_whitespace()
                .next()?
                .parse::<f64>()
                .ok()
        })
    };
    let (lufs, peak) = (metric("I:")?, metric("Peak:")?);
    (lufs >= -60. && peak.is_finite()).then(|| audio::loudness_gain(lufs, peak))
}

#[cfg(test)]
pub(crate) mod latency;

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn track(url: String, seconds: u32) -> Arc<Track> {
        Arc::new(Track {
            initial: None,
            secondary: None,
            checked: std::time::Instant::now(),
            meta: json!({"url":url,"duration":seconds}),
            site: "localhost".into(),
            audio: Stream {
                url,
                headers: String::new(),
            },
            video: None,
            proxy: String::new(),
        })
    }

    #[tokio::test]
    async fn lookahead_does_not_reopen_the_crossfade_candidate() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path());
        let source = Source {
            track: track("https://example.test/mix".into(), 18),
            local: None,
            gain: 0.,
            expected: 18.,
        };
        let next = |key: &str| Next {
            key: key.into(),
            position: 0.,
            gain: Some(0.),
            remote: Some((source.track.clone(), source.expected)),
            draining: true,
        };
        cache.prime(vec![next("mix"), next("later")]);
        let later = cache.data.lock().decoders["later"].task.id();
        {
            // Claim the standby without yielding to its FFmpeg worker.
            let opening = cache.prepare("mix", &source, 0.);
            tokio::pin!(opening);
            tokio::select! {
                biased;
                _ = &mut opening => panic!("worker has not run yet"),
                _ = std::future::ready(()) => {}
            }
            assert!(!cache.has_start("mix"));
            cache.prime(vec![next("mix"), next("later")]);
            assert!(
                !cache.has_start("mix"),
                "reopened the candidate during drain"
            );
            let mut data = cache.data.lock();
            data.prime();
            assert!(!data.decoders.contains_key("mix"));
            assert_eq!(data.decoders["later"].task.id(), later);
        }
        // A cancelled transition must not block a future queue prediction.
        cache.prime(vec![next("mix")]);
        assert!(cache.has_start("mix"));
    }

    #[tokio::test]
    async fn reordering_the_lookahead_reuses_matching_starts_and_drops_other_work() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path());
        let sources =
            ["one", "two", "three"].map(|key| track(format!("https://example.test/{key}"), 3));
        let next = |i: usize, position| Next {
            key: i.to_string(),
            position,
            gain: Some(0.),
            remote: Some((sources[i].clone(), 3.)),
            draining: false,
        };
        cache.prime(vec![next(0, 0.), next(1, 0.), next(2, 0.), next(0, 2.)]);
        let ids = {
            let data = cache.data.lock();
            assert_eq!(data.decoders.len(), 3);
            assert_eq!(data.decoders["0"].seek, 0.);
            ["0", "1", "2"].map(|k| data.decoders[k].task.id())
        };
        // The last speculative open may still be waiting for a slot.
        cache.data.lock().decoders.get_mut("2").unwrap().created -= Duration::from_secs(5);
        cache.prime(vec![next(2, 0.), next(0, 1.)]);
        {
            let data = cache.data.lock();
            assert_eq!(data.decoders.len(), 2);
            assert_eq!(data.decoders["2"].task.id(), ids[2]);
            assert_ne!(data.decoders["0"].task.id(), ids[0]);
            assert!(!data.decoders.contains_key("1"));
        }
        cache.retain_jobs(&HashSet::from(["2".to_owned()]));
        // A later cache completion must not recreate cancelled playlist jobs.
        cache.data.lock().prime();
        assert!(cache.has_start("2") && !cache.has_start("0"));
        cache.prime(Vec::new());
        assert!(cache.data.lock().decoders.is_empty());
    }

    #[test]
    fn quick_analysis_is_limited_to_known_audio_paths() {
        assert!(fast_probe("https://cdn.test/music.WAV?signature=x"));
        assert!(fast_probe("https://cdn.test/music.mp3"));
        assert!(!fast_probe("https://cdn.test/video.m3u8?track=a.mp3"));
        assert!(!fast_probe("https://cdn.test/music.mp3/segments"));
        assert!(!fast_probe("https://cdn.test/other.webm"));
    }

    #[tokio::test]
    async fn moving_a_track_to_the_head_promotes_an_already_waiting_download() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path());
        let _full = cache
            .slots
            .acquire_many(music::MAX_PREFETCH as u32)
            .await
            .unwrap();
        let wait = cache.download_slot("next");
        tokio::pin!(wait);
        assert!(futures_util::poll!(&mut wait).is_pending());
        cache.prioritize("next".into());
        let _head = timeout(Duration::from_secs(1), wait).await.unwrap();
        assert_eq!(cache.priority_slot.available_permits(), 0);
        assert!(futures_util::poll!(Box::pin(cache.download_slot("later"))).is_pending());
    }

    #[test]
    fn file_limit_keeps_active_copies_usable_for_seeks() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path());
        let insert = |id: usize| {
            let key = id.to_string();
            let copy = Cached {
                path: Arc::new(CacheFile {
                    path: tempfile::NamedTempFile::new_in(dir.path())
                        .unwrap()
                        .into_temp_path(),
                    bytes: cache.reserve(1).unwrap(),
                }),
                track: track(key.clone(), 2),
                key,
                seconds: 2.,
            };
            cache.data.lock().store_copy(copy);
        };
        for id in 0..12 {
            insert(id);
        }
        let playing = cache.file("0").unwrap();
        insert(12);
        assert!(Arc::ptr_eq(&playing.path, &cache.file("0").unwrap().path));
        assert!(cache.file("1").is_none());
        assert_eq!(cache.bytes.available_permits(), CACHE_BYTES - 12);
        drop(playing);
        insert(13);
        assert!(cache.file("0").is_none());

        // Even when every file is pinned the index stays bounded, and
        // evicted bytes remain charged until the last reader releases them.
        let held = cache.data.lock().ready.clone();
        insert(14);
        assert_eq!(cache.data.lock().ready.len(), 12);
        assert_eq!(cache.bytes.available_permits(), CACHE_BYTES - 13);
        drop(held);
        assert_eq!(cache.bytes.available_permits(), CACHE_BYTES - 12);
    }

    #[test]
    fn byte_limit_accounts_for_active_and_incomplete_files() {
        let dir = tempfile::tempdir().unwrap();
        let mut cache = Cache::new(dir.path());
        Arc::get_mut(&mut cache).unwrap().bytes = Arc::new(Semaphore::new(12));
        for key in ["pinned", "old", "new"] {
            let path = Arc::new(CacheFile {
                path: tempfile::NamedTempFile::new().unwrap().into_temp_path(),
                bytes: cache.reserve(4).unwrap(),
            });
            cache.data.lock().ready.push_back(Cached {
                key: key.into(),
                path,
                track: track(key.into(), 2),
                seconds: 2.,
            });
        }
        let playing = cache.file("pinned").unwrap();
        let busy = cache.reserve(3).unwrap();
        assert!(cache.file("old").is_none());
        assert!(cache.file("new").is_some());
        cache.invalidate("pinned");
        assert!(playing.path.is_file());
        assert!(cache.reserve(6).is_err());
        assert_eq!(cache.bytes.available_permits(), 5);
        drop(playing);
        drop(busy);
        assert_eq!(cache.bytes.available_permits(), 12);
    }

    #[tokio::test]
    async fn a_late_short_copy_cannot_replace_the_confirmed_duration() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path());
        let backup = Backup {
            cache: &cache,
            key: "song",
            gain: 0.,
            probed: Default::default(),
        };
        backup.probed.set(Some(180.)).unwrap();
        cache.data.lock().ready.push_back(Cached {
            key: "song".into(),
            path: Arc::new(CacheFile {
                path: tempfile::NamedTempFile::new().unwrap().into_temp_path(),
                bytes: cache.reserve(0).unwrap(),
            }),
            track: track("song".into(), 0),
            seconds: 67.2,
        });
        assert_eq!(backup.duration(), 180.);
        assert!(
            backup
                .resume(45., 0.)
                .await
                .err()
                .unwrap()
                .is::<ShortRecording>()
        );
        assert!(cache.file("song").is_none());
    }

    #[tokio::test]
    async fn cache_batches_short_pipe_reads_without_losing_the_tail() {
        let input: Vec<u8> = (0..=255).cycle().take(128 * 1024 + 19).collect();
        let parts = input.chunks(4096).map(Ok::<_, std::io::Error>);
        let mut audio = tokio_util::io::StreamReader::new(futures_util::stream::iter(parts));
        let mut chunk = vec![0; 64 * 1024];
        let mut output = Vec::new();
        for expected in [65536, 65536, 19, 0] {
            let n = read_cache_block(&mut audio, &mut chunk).await.unwrap();
            assert_eq!(n, expected);
            output.extend_from_slice(&chunk[..n]);
        }
        assert_eq!(output, input);
    }

    #[tokio::test]
    async fn progress_does_not_hide_decoder_failures() {
        let report = b"out_time_us=2000000\nprogress=end\n";
        assert_eq!(download_duration(&report[..]).await.unwrap().0, 2.);
        let error = b"decoder error\nout_time_us=2000000\nprogress=end\n";
        assert!(download_duration(&error[..]).await.is_err());
    }

    #[tokio::test]
    #[ignore = "Requires FFmpeg. Uses only synthetic loopback audio, no output device."]
    async fn streamed_cache_is_seekable_and_partial_download_releases_its_budget() {
        use axum::{Router, routing::get};
        let wav = ffmpeg()
            .args([
                "-f",
                "lavfi",
                "-i",
                "anullsrc=r=44100:cl=stereo",
                "-t",
                "2",
                "-f",
                "wav",
                "pipe:1",
            ])
            .output()
            .await
            .unwrap();
        assert!(wav.status.success());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let source = track(
            format!("http://{}/audio.wav", listener.local_addr().unwrap()),
            2,
        );
        let routes = Router::new().route(
            "/audio.wav",
            get(move || {
                let bytes = wav.stdout.clone();
                async move { ([("content-type", "audio/wav")], bytes) }
            }),
        );
        let server = tokio::spawn(async move { axum::serve(listener, routes).await.unwrap() });
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path());
        let budget = cache.reserve(CACHE_BYTES - 64 * 1024).unwrap();
        assert!(download(&cache, &source, 2.).await.is_err());
        assert_eq!(cache.bytes.available_permits(), 64 * 1024);
        drop(budget);
        let (file, seconds) = download(&cache, &source, 2.).await.unwrap();
        assert_eq!(
            file.path.metadata().unwrap().len() as usize,
            file.bytes.num_permits()
        );
        // An older stream that can still deliver PCM must remain usable
        // even after the server stops accepting new connections.
        let remote = Source {
            track: source.clone(),
            local: None,
            gain: 0.,
            expected: 2.,
        };
        cache.prime(vec![Next {
            key: "long".into(),
            position: 0.,
            gain: Some(0.),
            remote: Some((source.clone(), 2.)),
            draining: false,
        }]);
        timeout(Duration::from_secs(3), async {
            while !cache.data.lock().decoders["long"].task.is_finished() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        server.abort();
        let _ = server.await;
        {
            let mut d = cache.data.lock();
            let held = d.decoders.get_mut("long").unwrap();
            let task = held.task.id();
            held.created -= Duration::from_secs(6);
            d.prime();
            assert_eq!(
                d.decoders["long"].task.id(),
                task,
                "discarded healthy audio by age"
            );
        }
        let mut streamed = cache.prepare("long", &remote, 0.).await.unwrap();
        streamed
            .child
            .stdout
            .take()
            .unwrap()
            .read_to_end(&mut streamed.bytes)
            .await
            .unwrap();
        assert_eq!(
            streamed.bytes.len(),
            44100 * 4 * 2,
            "the readiness check must not consume samples"
        );
        assert!(streamed.child.wait().await.unwrap().success());
        assert!(streamed.errors.await.unwrap().unwrap().is_empty());

        let local = Source {
            track: source,
            local: Some(Arc::new(file)),
            gain: 0.,
            expected: seconds,
        };
        let next = |gain| Next {
            key: "test".into(),
            position: 1.,
            gain,
            remote: None,
            draining: false,
        };
        cache.prime(vec![next(None)]);
        {
            let mut data = cache.data.lock();
            assert!(data.decoders.is_empty());
            data.ready.push_back(Cached {
                key: "test".into(),
                path: local.local.clone().unwrap(),
                track: local.track.clone(),
                seconds,
            });
            data.prime();
            let decoder = &data.decoders["test"];
            assert!(decoder.matches(&local, 1.));
            assert!(!decoder.matches(&local, 0.));
            data.gains["test"] = json!(2.);
            data.prime();
            assert!(!data.decoders["test"].matches(&local, 1.));
        }
        cache.prime(vec![next(Some(0.))]);
        let mut prepared = cache.prepare("test", &local, 1.).await.unwrap();
        // The decoder remains claimed while its intro is being analysed.
        cache.prime(vec![next(Some(0.))]);
        assert!(cache.data.lock().decoders.is_empty());
        let mut pcm = prepared.bytes;
        prepared
            .child
            .stdout
            .take()
            .unwrap()
            .read_to_end(&mut pcm)
            .await
            .unwrap();
        assert!(prepared.child.wait().await.unwrap().success());
        assert!(prepared.errors.await.unwrap().unwrap().is_empty());
        let frames = pcm.len() / 4;
        assert!(
            frames.abs_diff(44100) < 100,
            "{frames} frames after 1s seek"
        );
    }

    #[tokio::test]
    #[ignore = "Requires FFmpeg and muted Windows audio"]
    async fn ready_copy_takes_over_when_only_the_first_pcm_block_arrived() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path());
        let file = tempfile::NamedTempFile::new().unwrap().into_temp_path();
        let status = ffmpeg()
            .args([
                "-f",
                "lavfi",
                "-i",
                "anullsrc=r=44100:cl=stereo",
                "-t",
                "1",
                "-f",
                "wav",
                "-y",
            ])
            .arg(&file)
            .status()
            .await
            .unwrap();
        assert!(status.success());
        cache.data.lock().ready.push_back(Cached {
            key: "song".into(),
            path: Arc::new(CacheFile {
                path: file,
                bytes: cache.reserve(0).unwrap(),
            }),
            track: track("song".into(), 1),
            seconds: 1.,
        });
        // Keep stdin open without sending another block, like a stalled CDN.
        let mut child = ffmpeg()
            .args(["-f", "s16le", "-i", "pipe:0", "-f", "s16le", "pipe:1"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let pcm = Prepared {
            errors: tokio::spawn(diagnostics(child.stderr.take().unwrap())),
            child,
            bytes: vec![0; 16384],
            seek: 0.,
            expected: 1.,
            _local: None,
            claim: None,
        };
        let playback = Playback::new();
        playback.volume(0., 0.);
        let backup = Backup {
            cache: &cache,
            key: "song",
            gain: 0.,
            probed: Default::default(),
        };
        timeout(Duration::from_secs(5), async {
            let mut out = pcm
                .play(playback.clone(), &json!({}), |_| {}, &backup, None, |_| {})
                .await?;
            out.finish().await
        })
        .await
        .unwrap()
        .unwrap();
        println!(
            "first block = 92.88 ms, inserted silence = {} frames",
            playback.inserted_silence()
        );
        assert_eq!(playback.inserted_silence(), 0);
        assert!((playback.played() - 1.).abs() < 0.001);
    }

    #[tokio::test]
    #[ignore = "Uses FFmpeg and a loopback WebM connection cut at half the promised length"]
    async fn webm_range_repair_preserves_samples_and_cache() {
        use tokio::io::AsyncBufReadExt;
        // A non-silent recording makes a rewind or skipped packet observable.
        let generated = ffmpeg()
            .args([
                "-f",
                "lavfi",
                "-i",
                "sine=f=613:sample_rate=48000:d=8",
                "-ac",
                "2",
                "-c:a",
                "libopus",
                "-f",
                "webm",
                "pipe:1",
            ])
            .output()
            .await
            .unwrap();
        assert!(generated.status.success());
        let data = generated.stdout;
        let split = data.len() / 2;
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let server = tokio::spawn(async move {
            loop {
                let (socket, _) = listener.accept().await.unwrap();
                let mut socket = BufReader::new(socket);
                let mut line = String::new();
                let mut start = 0;
                let mut cut = false;
                loop {
                    line.clear();
                    if socket.read_line(&mut line).await.unwrap() == 0 || line == "\r\n" {
                        break;
                    }
                    if line.starts_with("GET /cut") {
                        cut = true;
                    }
                    if let Some(range) = line.strip_prefix("Range: bytes=") {
                        start = range.split('-').next().unwrap().parse::<usize>().unwrap();
                    }
                }
                tx.send(start).unwrap();
                let size = data.len();
                let header = format!(
                    "HTTP/1.1 206 Partial Content\r\nConnection: close\r\nContent-Type: audio/webm\r\nAccept-Ranges: bytes\r\nContent-Length: {}\r\nContent-Range: bytes {start}-{}/{size}\r\n\r\n",
                    size - start,
                    size - 1
                );
                let end = if cut && start == 0 { split } else { size };
                let mut socket = socket.into_inner();
                socket.write_all(header.as_bytes()).await.unwrap();
                socket.write_all(&data[start..end]).await.unwrap();
                socket.shutdown().await.unwrap();
            }
        });
        let decode = async |url: String| {
            let source = Source {
                track: track(url, 8),
                local: None,
                gain: 0.,
                expected: 8.,
            };
            let mut pcm = source.prepare(0.).await.unwrap();
            let mut data = Vec::new();
            loop {
                data.extend_from_slice(&pcm.bytes);
                if !pcm.read_block(audio::pcm_time(data.len()).0).await.unwrap() {
                    return data;
                }
            }
        };
        let reference = decode(format!("{base}/full.webm")).await;
        assert_eq!(reference.len(), 8 * 44100 * 4);
        let url = format!("{base}/cut.webm");
        let repaired = decode(url.clone()).await;
        assert!(repaired == reference, "range repair changed PCM");
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path());
        let (_, seconds) = download(&cache, &track(url, 8), 8.).await.unwrap();
        assert!((seconds - 8.).abs() < 0.05);
        server.abort();
        let mut offsets = Vec::new();
        while let Ok(start) = rx.try_recv() {
            offsets.push(start);
        }
        assert_eq!(offsets, [0, 0, split, 0, split]);
    }

    #[tokio::test]
    async fn transfer_warnings_require_a_complete_recording() {
        let line = "[https @ 123] Stream ends prematurely at 1130496, should be 2265067";
        assert!(validate(true, line, 0., 135., 135.).is_ok());
        assert!(validate(true, line, 0., 67.174, 135.).is_err());
        assert!(validate(true, line, 0., 135., 0.).is_err());
        assert!(validate(false, line, 0., 135., 135.).is_err());
        let fatal = format!(
            "{}[in#0/matroska,webm @ 456] Read error\n",
            format!("{line}\n").repeat(250)
        );
        let message = diagnostics(fatal.as_bytes()).await.unwrap();
        assert!(message.contains("Read error"));
        let err = validate(true, &message, 0., 135., 135.).unwrap_err();
        assert!(music::connection_lost(&err));
        let err = download_duration(fatal.as_bytes()).await.unwrap_err();
        assert!(music::connection_lost(&err));
        let probe = "[info] Duration\n[https @ 123] [error] Stream ends prematurely at 1\n[error] Read error\n";
        let tagged = decoder_errors(BufReader::new(probe.as_bytes()).lines(), |l| {
            l.contains("[error]")
        })
        .await
        .unwrap();
        assert!(!tagged.contains("Duration"));
        assert!(tagged.contains("Read error"));
        assert!(validate(true, &tagged, 0., 135., 135.).is_err());
    }

    #[test]
    fn premature_eof_is_not_completion() {
        assert!(validate(false, "reset", 0., 0.25, 180.).is_err());
        assert!(validate(true, "", 0., 0.25, 180.).is_err());
        assert!(validate(true, "", 91., 12., 180.).is_err());
        assert!(validate(true, "Read error", 0., 20., 0.).is_err());
        assert!(validate(true, "", 0., 0.75, 0.).is_err());
        assert!(validate(true, "", 0., 0.75, 0.75).is_ok());
        assert!(validate(true, "", 0., 0., 0.).is_err());
        assert!(validate(true, "", 90., 89.8, 180.).is_ok());
        assert!(validate(true, "", 0., 180., 0.).is_ok());
    }
}
