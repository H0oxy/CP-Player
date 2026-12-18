//! FFmpeg processes and the session audio cache.
use crate::{
    audio::{self, Output, Playback},
    music::{self, Stream, Track, string},
    store,
};
use anyhow::{Context, Result, ensure};
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Duration,
};
use tempfile::TempPath;
use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::{Child, Command},
    sync::Semaphore,
    time::timeout,
};

fn ffmpeg() -> Command {
    let mut cmd = music::command("ffmpeg");
    cmd.args(["-nostdin", "-hide_banner", "-loglevel", "error", "-nostats"]);
    cmd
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

pub fn clip(track: &Track, seek: f64) -> Option<Child> {
    let mut cmd = ffmpeg();
    remote(&mut cmd, track.video.as_ref()?, &track.proxy, seek);
    cmd.args([
        "-an",
        "-sn",
        "-c:v",
        "copy",
        "-f",
        "mp4",
        "-movflags",
        "frag_keyframe+empty_moov+default_base_moof",
        "pipe:1",
    ])
    .stdout(Stdio::piped())
    .stderr(Stdio::null())
    .spawn()
    .ok()
}

// Some CDNs close cleanly, and FFmpeg can report success on a short file.
// Allow for encoder delay, imprecise container timestamps and rounded metadata.
fn validate(success: bool, errors: &str, start: f64, seconds: f64, duration: f64) -> Result<()> {
    ensure!(success && errors.is_empty(), "ошибка FFmpeg: {errors}");
    ensure!(seconds > 0., "площадка не отдала звук");
    check_duration(start + seconds, duration)
}

pub fn check_duration(end: f64, duration: f64) -> Result<()> {
    // A tiny but syntactically valid response is a common failure mode. Only
    // trust such short audio if the catalogue actually described a short track.
    ensure!(
        duration > 0. || end >= 3.,
        "вместо трека получено {end:.2} с звука без подтверждённой длительности"
    );
    let tolerance = (duration * 0.02).clamp(0.35, 2.);
    ensure!(
        duration <= 0. || end + tolerance >= duration,
        "обрыв на {end:.2} из {duration:.2} с"
    );
    Ok(())
}

pub struct Source {
    pub track: Arc<Track>,
    pub local: Option<Arc<TempPath>>,
    pub gain: f64,
    pub expected: f64,
}

// Drain diagnostics concurrently, even after the retained sample is full.
// Otherwise a full stderr pipe can deadlock the PCM reader.
async fn diagnostics(mut pipe: impl AsyncRead + Unpin) -> Result<String> {
    let mut buf = [0u8; 4096];
    let mut data = Vec::new();
    loop {
        let n = pipe.read(&mut buf).await?;
        if n == 0 {
            break;
        }
        if data.len() < 8192 {
            data.extend_from_slice(&buf[..n]);
        }
    }
    Ok(music::sanitize(&String::from_utf8_lossy(&data)))
}

impl Source {
    fn decoder(&self, seek: f64) -> Result<Child> {
        let mut cmd = ffmpeg();
        if let Some(path) = &self.local {
            cmd.args(["-protocol_whitelist", "file"]);
            if seek > 0. {
                cmd.arg("-ss").arg(format!("{seek:.6}"));
            }
            cmd.arg("-i").arg(&**path);
        } else {
            remote(&mut cmd, &self.track.audio, &self.track.proxy, seek);
        }
        cmd.arg("-vn");
        if let Some(filter) = audio::filter(self.gain) {
            cmd.args(["-af", &filter]);
        }
        cmd.args(["-f", "s16le", "-ac", "2", "-ar", "44100", "pipe:1"])
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .context("не удалось запустить FFmpeg")
    }

    pub async fn play(
        &self,
        seek: f64,
        playback: Playback,
        settings: &Value,
        notice: impl Fn(String) + Send + 'static,
    ) -> Result<()> {
        let mut child = self.decoder(seek)?;
        let mut stdout = child.stdout.take().unwrap();
        let stderr = child.stderr.take().unwrap();
        let decode = async {
            let mut out = Output::open(
                playback.clone(),
                string(settings, "device_self"),
                string(settings, "device_stream"),
                notice,
            )?;
            let mut bytes = [0u8; 16384];
            let stream = async {
                loop {
                    let n = timeout(Duration::from_secs(22), stdout.read(&mut bytes))
                        .await
                        .context("нет данных от FFmpeg")??;
                    if n == 0 {
                        break;
                    }
                    out.write(&bytes[..n]).await?;
                }
                Ok::<_, anyhow::Error>(timeout(Duration::from_secs(5), child.wait()).await??)
            }
            .await;
            out.finish().await?;
            stream
        };
        let (status, err) = tokio::try_join!(decode, diagnostics(stderr))?;
        if playback.played() == 0.
            && self.track.audio.url.contains("googlevideo.com")
            && self.local.is_none()
        {
            anyhow::bail!(
                "YouTube не отдаёт звук. Проверьте, что googlevideo.com и youtube.com идут через один маршрут или VPN"
            );
        }
        validate(
            status.success(),
            &err,
            seek,
            playback.played(),
            self.expected,
        )
    }
}

#[derive(Clone)]
pub struct Cached {
    key: String,
    pub path: Arc<TempPath>,
    pub track: Arc<Track>,
    pub seconds: f64,
}

struct Data {
    ready: VecDeque<Cached>,
    busy: HashMap<String, tokio::task::AbortHandle>,
    gains: Value,
}

pub struct Cache {
    data: Mutex<Data>,
    slots: Semaphore,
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
            }),
            slots: Semaphore::new(2),
            gains,
        })
    }

    pub fn file(&self, key: &str) -> Option<Cached> {
        self.data
            .lock()
            .ready
            .iter()
            .find(|item| item.key == key)
            .cloned()
    }
    pub fn invalidate(&self, key: &str) {
        self.data.lock().ready.retain(|item| item.key != key);
    }
    pub fn gain(&self, key: &str) -> f64 {
        self.data.lock().gains[key].as_f64().unwrap_or_default()
    }
    // Drop stale work, including downloads still waiting on a semaphore.
    // Completed files remain in the session cache for repeats.
    pub fn retain_jobs(&self, wanted: &HashSet<String>) {
        self.data.lock().busy.retain(|key, job| {
            if !wanted.contains(key) {
                job.abort();
                return false;
            }
            !job.is_finished()
        });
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
            let _slot = cache.slots.acquire().await.unwrap();
            let path = if let Some(path) = cached {
                Some(path)
            } else {
                match download(&track, expected).await {
                    Ok((path, seconds)) => {
                        let path = Arc::new(path);
                        let mut d = cache.data.lock();
                        d.ready.retain(|entry| entry.key != key);
                        d.ready.push_back(Cached {
                            key: key.clone(),
                            path: path.clone(),
                            track,
                            seconds,
                        });
                        if d.ready.len() > 12 {
                            d.ready.pop_front();
                        }
                        Some(path)
                    }
                    Err(e) => {
                        crate::log(format!("Кэш: {e}"));
                        None
                    }
                }
            };
            if measure
                && let Some(path) = path
                && let Some(gain) = measure_gain(&path).await
            {
                let mut d = cache.data.lock();
                let map = d.gains.as_object_mut().unwrap();
                if map.len() >= 5000
                    && let Some(old) = map.keys().next().cloned()
                {
                    map.remove(&old);
                }
                map.insert(key.clone(), json!(gain));
                if let Err(e) = store::write_json(&cache.gains, &d.gains) {
                    crate::log(format!("loudness.json: {e}"))
                }
            }
        });
        d.busy.insert(job_key, job.abort_handle());
    }
}

async fn download(t: &Track, expected: f64) -> Result<(TempPath, f64)> {
    let path = tempfile::Builder::new()
        .prefix("cp-player-")
        .suffix(".mka")
        .tempfile()?
        .into_temp_path();
    let mut cmd = ffmpeg();
    cmd.args(["-progress", "pipe:1", "-stats_period", "5"]);
    remote(&mut cmd, &t.audio, &t.proxy, 0.);
    let result = timeout(
        Duration::from_secs(600),
        cmd.args(["-vn", "-c:a", "copy", "-f", "matroska", "-y"])
            .arg(&path)
            .output(),
    )
    .await??;
    let progress = String::from_utf8_lossy(&result.stdout);
    let secs = progress
        .lines()
        .rev()
        .find_map(|s| s.strip_prefix("out_time_us=")?.parse::<f64>().ok())
        .unwrap_or_default()
        / 1e6;
    validate(
        result.status.success(),
        &music::sanitize(&String::from_utf8_lossy(&result.stderr)),
        0.,
        secs,
        expected,
    )?;
    Ok((path, secs))
}

async fn measure_gain(path: &Path) -> Option<f64> {
    let mut cmd = music::command("ffmpeg");
    cmd.args([
        "-hide_banner",
        "-nostats",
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
mod tests {
    use super::*;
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
