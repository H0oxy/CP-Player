//! Resolve catalog metadata and signed stream URLs using the standalone yt-dlp.
pub mod direct;
pub mod fallback;
pub mod jam;
mod sources;
pub(crate) mod youtube;
use anyhow::{Context, Result, ensure};
use regex::Regex;
use serde_json::{Value, json};
use std::{
    path::PathBuf,
    process::Stdio,
    sync::LazyLock,
    time::{Duration, Instant},
};
use tokio::{process::Command, sync::Semaphore, time::timeout};
use url::Url;

const FORMAT: &str = "bv*[height<=480][vcodec^=avc1]+ba/bv*[height<=480]+ba/b[height<=480]/b/ba";

pub fn tool(name: &str) -> PathBuf {
    let exe = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.into()
    };
    if let Ok(mut dir) = std::env::current_exe() {
        dir.pop();
        let bundled = dir.join("tools").join(&exe);
        if bundled.is_file() {
            return bundled;
        }
    }
    exe.into()
}

pub fn command(name: &str) -> Command {
    let mut cmd = Command::new(tool(name));
    #[cfg(windows)]
    cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
    cmd.kill_on_drop(true).stdin(Stdio::null());
    cmd
}

fn host(url: &str) -> String {
    Url::parse(url)
        .ok()
        .and_then(|u| {
            u.host_str()
                .map(|h| h.trim_start_matches("www.").to_owned())
        })
        .unwrap_or_default()
}

pub fn allow(page: &str, settings: &Value) -> Result<()> {
    let h = host(page);
    let allowed = settings["music_sites"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .any(|s| {
            let domain = s.trim().trim_start_matches("www.");
            !domain.is_empty() && (h == domain || h.ends_with(&format!(".{domain}")))
        });
    ensure!(
        http(page) && allowed,
        crate::tr!("сайт {h} не разрешён", "the site {h} is not allowed")
    );
    Ok(())
}

fn http(url: &str) -> bool {
    url.starts_with("https://") || url.starts_with("http://")
}

pub fn query(text: &str, settings: &Value) -> Result<String> {
    static DOMAIN: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?i)^([\w-]+\.)+[a-z]{2,}(/\S*)?$").unwrap());
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let first = text
        .split_whitespace()
        .next()
        .context(crate::i18n::text("пустой заказ", "empty request"))?;
    if first.contains("://") || DOMAIN.is_match(first) {
        let page = if first.contains("://") {
            first.to_owned()
        } else {
            format!("https://{first}")
        };
        allow(&page, settings)?;
        return Ok(page);
    }
    allow("https://youtube.com", settings).context(crate::i18n::text(
        "нужна ссылка, поиск по YouTube отключён",
        "YouTube search is off. Enter a link",
    ))?;
    Ok(format!("ytsearch1:{text}"))
}

fn check(info: &Value, settings: &Value) -> Result<()> {
    ensure!(
        !live(info),
        crate::i18n::text(
            "прямые трансляции не заказываются",
            "live streams cannot be requested"
        )
    );
    allow(string(info, "webpage_url"), settings)?;
    let limit = settings["music_max_minutes"].as_u64().unwrap_or_default();
    if limit > 0 {
        let dur = info["duration"]
            .as_f64()
            .filter(|n| *n > 0.)
            .context(crate::i18n::text(
                "неизвестна длительность",
                "unknown duration",
            ))?;
        ensure!(
            dur <= limit as f64 * 60.,
            crate::tr!("длиннее {limit} мин", "longer than {limit} min")
        );
    }
    for (field, key, label) in [
        (
            "view_count",
            "music_min_views",
            crate::i18n::text("просмотров", "views"),
        ),
        (
            "like_count",
            "music_min_likes",
            crate::i18n::text("лайков", "likes"),
        ),
    ] {
        let min = settings[key].as_u64().unwrap_or_default();
        if min > 0 {
            let actual = info[field].as_u64().with_context(|| {
                crate::tr!(
                    "площадка не показывает число {label}",
                    "the source does not report the number of {label}"
                )
            })?;
            ensure!(
                actual >= min,
                crate::tr!(
                    "{actual} {label}, нужно от {min}",
                    "{label}: {actual}, minimum {min}"
                )
            );
        }
    }
    Ok(())
}

pub fn sanitize(error: &str) -> String {
    static URL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)https?://\S+").unwrap());
    let clean = URL.replace_all(error, crate::i18n::text("<ссылка>", "<link>"));
    clean.trim().chars().take(400).collect()
}

// Only an explicit rights restriction is final. A generic "Video unavailable"
// can also be a transient extraction or network failure.
#[derive(Clone, Debug)]
pub struct Unavailable(pub String);

impl std::fmt::Display for Unavailable {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Unavailable {}

// A sign-in challenge affects the YouTube session. Never cache it as
// a permanent failure of the recording or retry it like a socket error.
#[derive(Debug)]
pub(crate) struct YoutubeVerification;

impl std::fmt::Display for YoutubeVerification {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(crate::i18n::text(
            "YouTube просит войти и подтвердить, что вы не робот",
            "YouTube asks you to sign in to confirm you're not a bot",
        ))
    }
}

impl std::error::Error for YoutubeVerification {}

pub(crate) fn can_retry(error: &anyhow::Error) -> bool {
    !error.is::<Unavailable>() && !error.is::<YoutubeVerification>()
}

// yt-dlp and FFmpeg report socket failures as text. Rights blocks and
// ordinary unsupported formats cannot be fixed by retrying a connection.
pub fn connection_lost(error: &anyhow::Error) -> bool {
    if !can_retry(error) {
        return false;
    }
    if error.is::<tokio::time::error::Elapsed>() {
        return true;
    }
    let message = format!("{error:#}").to_lowercase();
    [
        "timed out",
        "timeout",
        "connection reset",
        "connection aborted",
        "connection refused",
        "connection to tcp",
        "network is unreachable",
        "network unreachable",
        "network is down",
        "network is offline",
        "no route to host",
        "failed to resolve",
        "getaddrinfo",
        "temporary failure in name resolution",
        "name or service not known",
        "name resolution",
        "remote end closed",
        "youtube не ответил вовремя",
        "истекло время ожидания yt-dlp",
        "io error: error number -138 occurred",
        "stream ends prematurely",
        "error in the pull function",
        "io error: end of file",
        "server disconnected",
        "unexpected eof",
        "http error 502",
        "http error 503",
        "http error 504",
        "server returned 5xx",
        "502 bad gateway",
        "503 service unavailable",
        "504 gateway timeout",
        "нет данных от ffmpeg",
        "no data from ffmpeg",
    ]
    .iter()
    .any(|needle| message.contains(needle))
}

pub(crate) fn extraction_error(stderr: &str) -> anyhow::Error {
    // Check the error line before truncating diagnostics. yt-dlp can emit
    // warnings first and uses both straight and curved apostrophes.
    if stderr.lines().any(|line| {
        let line = line.to_ascii_lowercase();
        line.contains("[youtube]")
            && line.contains("sign in to confirm")
            && line.contains("not a bot")
    }) {
        return YoutubeVerification.into();
    }
    let error = sanitize(stderr);
    let lower = error.to_ascii_lowercase();
    if lower.contains("[youtube]") {
        let claim = "blocked due to the claimed content by ";
        if let Some(i) = lower.find(claim) {
            let owner = error[i + claim.len()..]
                .lines()
                .next()
                .unwrap_or("")
                .trim_end_matches('.');
            let suffix = if owner.is_empty() || owner.chars().count() > 80 {
                String::new()
            } else {
                format!(" ({owner})")
            };
            return Unavailable(crate::tr!(
                "YouTube заблокировал видео по требованию правообладателя{suffix}",
                "YouTube blocked this video at the request of the copyright holder{suffix}"
            ))
            .into();
        }
        if lower.contains("on copyright grounds") || lower.contains("due to a copyright claim") {
            return Unavailable(
                crate::i18n::text(
                    "YouTube заблокировал видео по требованию правообладателя",
                    "YouTube blocked this video at the request of the copyright holder",
                )
                .into(),
            )
            .into();
        }
    }
    anyhow::anyhow!(
        "yt-dlp: {}",
        error.lines().next().unwrap_or(crate::i18n::text(
            "ошибка получения трека",
            "could not retrieve the track"
        ))
    )
}

// A scope follows nested retries and SoundCloud searches. Spawned preloads
// deliberately do not inherit it. All background users share the same limit.
tokio::task_local! {
    pub static URGENT: Option<(u64, Instant)>;
    pub static PRELOAD: tokio::sync::watch::Receiver<bool>;
}

// A prepared item can become current while still waiting behind two
// imports. Promote that same lookup instead of restarting extraction.
async fn background_permit(pool: &Semaphore) -> Result<Option<tokio::sync::SemaphorePermit<'_>>> {
    if URGENT.try_with(|_| ()).is_ok() {
        return Ok(None);
    }
    if let Ok(mut priority) = PRELOAD.try_with(Clone::clone) {
        tokio::select! {
            biased;
            result=priority.wait_for(|active|*active)=>{result?; Ok(None)},
            permit=pool.acquire()=>Ok(Some(permit?)),
        }
    } else {
        Ok(Some(pool.acquire().await?))
    }
}

pub fn timing(trace: Option<(u64, Instant)>, stage: &str) {
    if let Some((id, start)) = trace {
        crate::log(format!(
            "order={id} stage={stage} ms={}",
            start.elapsed().as_millis()
        ));
    }
}

// Resolve the entire lookahead concurrently while keeping a slot for a
// manual selection or an urgent request. Imports have their own lower cap.
pub const MAX_PREFETCH: usize = 5;
// Bounded recovery while a recording remains in the lookahead window.
pub const PRELOAD_RETRIES: [u64; 4] = [1, 5, 20, 60];
static BACKGROUND: Semaphore = Semaphore::const_new(MAX_PREFETCH);

async fn extract(query: &str, proxy: &str, options: &[&str]) -> Result<Value> {
    // Shared across lookups from the player, Twitch and simultaneous imports.
    static SLOTS: Semaphore = Semaphore::const_new(MAX_PREFETCH + 1);
    ensure!(
        http(query)
            || query.starts_with("ytsearch1:")
            || query.starts_with("ytsearch5:")
            || query.starts_with("scsearch5:"),
        crate::i18n::text("Нужна ссылка HTTP или HTTPS", "Enter an HTTP or HTTPS link")
    );
    let urgent = URGENT.try_with(|v| *v).ok();
    let _background = background_permit(&BACKGROUND).await?;
    let _slot = SLOTS.acquire().await?;
    timing(urgent.flatten(), "extract_start");
    let mut cmd = command("yt-dlp");
    cmd.args([
        "--ignore-config",
        "--no-warnings",
        "--no-progress",
        "--encoding",
        "utf-8",
        "--dump-single-json",
        "--socket-timeout",
        "15",
        "--retries",
        "1",
        "--extractor-retries",
        "1",
        "--js-runtimes",
        "node",
    ]);
    let deno = tool("deno");
    if deno.is_absolute() {
        cmd.arg("--js-runtimes")
            .arg(format!("deno:{}", deno.display()));
    }
    let ff = tool("ffmpeg");
    if ff.is_absolute() {
        cmd.arg("--ffmpeg-location").arg(ff);
    }
    if !proxy.is_empty() {
        cmd.args(["--proxy", proxy]);
    }
    let result = timeout(
        Duration::from_secs(90),
        cmd.args(options).arg("--").arg(query).output(),
    )
    .await
    .context(crate::i18n::text(
        "истекло время ожидания yt-dlp",
        "yt-dlp timed out",
    ))?
    .context(crate::i18n::text(
        "не удалось запустить yt-dlp",
        "could not start yt-dlp",
    ))?;
    timing(urgent.flatten(), "extract_end");
    if !result.status.success() {
        return Err(extraction_error(&String::from_utf8_lossy(&result.stderr)));
    }
    serde_json::from_slice(&result.stdout).context(crate::i18n::text(
        "не удалось прочитать данные yt-dlp",
        "could not read data from yt-dlp",
    ))
}

fn live(e: &Value) -> bool {
    e["is_live"] == true || matches!(e["live_status"].as_str(), Some("is_live" | "is_upcoming"))
}

pub fn string<'a>(obj: &'a Value, key: &str) -> &'a str {
    obj[key].as_str().unwrap_or_default()
}

fn first<'a>(v: &'a Value, keys: &[&str]) -> &'a str {
    keys.iter()
        .map(|k| string(v, k))
        .find(|x| !x.is_empty())
        .unwrap_or_default()
}

fn metadata(e: &Value) -> Value {
    let page = first(e, &["webpage_url", "url"]);
    let mut title = first(e, &["track", "title"]).to_owned();
    if title.is_empty() {
        // Only a filename can stand in for a missing title, never a signed
        // query or a fragment. Preserve the original URL for the player.
        title = page
            .split(['?', '#'])
            .next()
            .unwrap_or_default()
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .unwrap_or("?")
            .replace(['_', '-'], " ");
    }
    let mut thumb = string(e, "thumbnail").to_owned();
    if let Some(images) = e["thumbnails"].as_array() {
        let size = |t: &Value| t["width"].as_u64().unwrap_or(0);
        let width = images.iter().find(|t| string(t, "url") == thumb).map(size);
        if let Some(best) = images
            .iter()
            .filter(|t| !string(t, "url").is_empty())
            .max_by_key(|t| size(t))
            && (thumb.is_empty() || width.is_some_and(|w| size(best) > w))
        {
            thumb = string(best, "url").to_owned();
        }
    }
    if thumb.is_empty() && e["ie_key"] == "Youtube" && e["id"].is_string() {
        thumb = format!("https://i.ytimg.com/vi/{}/hqdefault.jpg", string(e, "id"));
    }
    json!({"url":page,"title":title,"artist":first(e,&["artist","channel","uploader"]),
        "duration":e["duration"].as_f64().unwrap_or_default(),"thumbnail":thumb})
}

pub async fn listing(
    url: &str,
    proxy: &str,
    single: bool,
) -> Result<(String, Vec<Value>, bool, bool)> {
    // A dock add may be a watch link with a list parameter. Resolve the
    // selected video only, and never fetch a whole list just to reject it.
    let mut opts = vec![
        "--flat-playlist",
        "--ignore-no-formats-error",
        "--playlist-end",
    ];
    if single {
        opts.extend(["1", "--no-playlist"]);
    } else {
        opts.push("501");
    }
    let info = extract(url, proxy, &opts).await?;
    let entries = info["entries"].as_array();
    let many = entries.is_some();
    let list = entries
        .map(Vec::as_slice)
        .unwrap_or(std::slice::from_ref(&info));
    let tracks = list
        .iter()
        .take(500)
        .filter(|e| !live(e))
        .map(metadata)
        .filter(|m| {
            let p = string(m, "url");
            http(p) && !(many && p.contains("/sets/"))
        })
        .collect();
    let title = info["title"]
        .as_str()
        .map(str::to_owned)
        .unwrap_or_else(|| host(url));
    Ok((title, tracks, many, list.len() > 500))
}

fn missing_format(error: &anyhow::Error) -> bool {
    let message = error.to_string().to_ascii_lowercase();
    !error.is::<Unavailable>()
        && (message.contains("requested format is not available")
            || message.contains("no video formats")
            || message.contains("no formats found"))
}

async fn one(q: &str, proxy: &str, light: bool) -> Result<Value> {
    lookup_one(q, proxy, light, false).await
}

async fn lookup_one(q: &str, proxy: &str, light: bool, analysis: bool) -> Result<Value> {
    let mut opts = vec!["--no-playlist", "--playlist-items", "1"];
    if light {
        opts.extend([
            "--ignore-no-formats-error",
            "--extractor-args",
            "youtube:player_skip=js;skip=dash,hls",
        ]);
    } else if analysis {
        // Prefer an indexed audio-only rendition for two bounded HTTP reads.
        opts.extend(["-f", "ba[ext=m4a][protocol=https]/ba/b"]);
    } else {
        opts.extend(["-f", FORMAT]);
    }
    let read = async |options: &[&str]| {
        let mut data = extract(q, proxy, options).await?;
        if data["entries"].is_array() {
            ensure!(
                data["entries"][0].is_object(),
                crate::i18n::text("ничего не найдено", "no results found")
            );
            data = data["entries"][0].take();
        }
        Ok(data)
    };
    if !fallback::youtube(q) && !q.starts_with("ytsearch1:") {
        return read(&opts).await;
    }
    let deadline = tokio::time::Instant::now() + Duration::from_secs(18);
    let lookup = async |args: &[&str]| {
        tokio::time::timeout_at(deadline, read(args))
            .await
            .context(crate::i18n::text(
                "YouTube не ответил вовремя",
                "YouTube timed out",
            ))?
    };
    if light || q.starts_with("ytsearch1:") {
        return lookup(&opts).await;
    }
    // Try direct renditions first. An audio-only match may still have a
    // clip in the manifests. Both attempts share the same deadline.
    let mut quick = opts.clone();
    quick.extend([
        "--extractor-args",
        "youtube:skip=dash,hls",
        "--socket-timeout",
        "6",
    ]);
    with_manifests(lookup(&quick).await, lookup(&opts), proxy, !analysis).await
}

async fn with_manifests(
    quick: Result<Value>,
    full: impl Future<Output = Result<Value>>,
    proxy: &str,
    need_clip: bool,
) -> Result<Value> {
    let audio_only = match quick {
        Ok(info) if live(&info) => return Ok(info),
        Ok(info) => match parse_track(&info, proxy) {
            Ok(track) if !need_clip || track.video.is_some() => return Ok(info),
            Ok(_) => info,
            Err(_) => return full.await,
        },
        Err(e) if missing_format(&e) => return full.await,
        Err(e) => return Err(e),
    };
    match full.await {
        Ok(info) if !live(&info) && parse_track(&info, proxy).is_err() => Ok(audio_only),
        Err(e) if !e.is::<Unavailable>() => Ok(audio_only),
        result => result,
    }
}

pub async fn meta(url: &str, proxy: &str) -> Result<Value> {
    let mut m = metadata(&one(url, proxy, true).await?);
    m.as_object_mut().unwrap().remove("url");
    Ok(m)
}

// Re-run the rules at queue insertion, including the original site before
// redirects and any alternate recording chosen during validation.
pub fn recheck(text: &str, meta: &Value, settings: &Value) -> Result<()> {
    let q = query(text, settings)?;
    let mut info = meta.clone();
    info["webpage_url"] = meta["url"].clone();
    check(&info, settings)?;
    for candidate in [meta, &json!({"url":q})] {
        if let Some(reason) = crate::store::banned(settings, candidate) {
            anyhow::bail!(reason);
        }
    }
    Ok(())
}

pub async fn vet(text: &str, s: &Value, imminent: bool) -> Result<(Value, Option<Track>)> {
    let q = query(text, s)?;
    let proxy = string(s, "music_proxy");
    if s["music_min_likes"].as_u64().unwrap_or_default() == 0
        && s["music_min_views"].as_u64().unwrap_or_default() == 0
        && let Some(track) = direct::probe(&q, proxy).await
    {
        recheck(text, &track.meta, s)?;
        return Ok((track.meta.clone(), Some(track)));
    }
    // Resolve imminent orders while the old track is still playing. Farther
    // down the queue a signed URL can expire, so just validate the metadata.
    let can_switch = (fallback::youtube(&q) || q.starts_with("ytsearch1:")) && fallback::enabled(s);
    let started = Instant::now();
    let mut lookup = one(&q, proxy, !imminent).await;
    // Keep at least part of the validation budget for the alternate site.
    if can_switch
        && lookup.as_ref().is_err_and(can_retry)
        && let Some(left) = Duration::from_secs(16).checked_sub(started.elapsed())
        && let Ok(retry) = timeout(left, one(&q, proxy, !imminent)).await
    {
        lookup = retry;
    }
    let info = match lookup {
        Err(err) if can_switch => {
            let Ok(original) = fallback::order_meta(&q, proxy).await else {
                anyhow::bail!(crate::tr!(
                    "{err}. Укажите исполнителя и название трека вместо ссылки",
                    "{err}. Enter the artist and track title instead of a link"
                ));
            };
            let track = fallback::find(&original, s, true)
                .await
                .map_err(|why| anyhow::anyhow!("{err}. {why}"))?;
            let mut meta = track.meta.clone();
            meta["from_youtube"] = json!(true);
            return Ok((meta, Some(track)));
        }
        result => result?,
    };
    check(&info, s)?;
    let track = imminent.then(|| parse_track(&info, proxy)).transpose()?;
    Ok((order_metadata(&info), track))
}

fn order_metadata(info: &Value) -> Value {
    let mut meta = metadata(info);
    for key in ["view_count", "like_count"] {
        meta[key] = info[key].clone();
    }
    meta
}

#[derive(Clone, Debug)]
pub struct Stream {
    pub url: String,
    pub headers: String,
}

impl Stream {
    fn from_format(format: &Value, info: &Value) -> Result<Self> {
        let url = string(format, "url");
        ensure!(
            http(url),
            crate::i18n::text("нет доступного потока HTTP", "no HTTP stream available")
        );
        let mut headers = String::new();
        if let Some(map) = format["http_headers"]
            .as_object()
            .or_else(|| info["http_headers"].as_object())
        {
            for (k, v) in map {
                if let Some(v) = v.as_str()
                    && !v.contains(['\r', '\n'])
                    && !k.contains(['\r', '\n'])
                {
                    headers.push_str(&format!("{k}: {v}\r\n"));
                }
            }
        }
        Ok(Self {
            url: url.into(),
            headers,
        })
    }
}

pub struct Track {
    pub initial: Option<direct::Initial>,
    pub checked: Instant,
    pub meta: Value,
    pub site: String,
    pub audio: Stream,
    pub secondary: Option<sources::Secondary>,
    pub video: Option<Stream>,
    pub proxy: String,
}

fn parse_track(info: &Value, proxy: &str) -> Result<Track> {
    ensure!(
        !live(info),
        crate::i18n::text(
            "прямые трансляции не играют",
            "live streams are not supported"
        )
    );
    let formats = info["requested_formats"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or(std::slice::from_ref(info));
    let codec = |f: &Value, key: &str| !matches!(string(f, key), "" | "none" | "unknown");
    let audio = formats
        .iter()
        .filter(|f| http(string(f, "url")))
        .find(|f| codec(f, "acodec"))
        .or_else(|| {
            formats
                .iter()
                .find(|f| f["acodec"] != "none" && !codec(f, "vcodec") && http(string(f, "url")))
        })
        .context(crate::i18n::text("нет звука", "no audio"))?;
    let video = formats
        .iter()
        .find(|f| {
            codec(f, "vcodec")
                || (formats.len() == 1 && f["vcodec"] != "none" && !codec(f, "acodec"))
        })
        .and_then(|v| Stream::from_format(v, info).ok());
    let mut meta = order_metadata(info);
    // Keep only an eligibility bit, never raw extractor JSON or signed URLs.
    meta["repeatable"] = json!(
        info["is_drm"] != true
            && info["has_drm"] != true
            && (matches!(string(info, "availability"), "public" | "unlisted")
                || (string(info, "availability").is_empty() && info["webpage_url"] == info["url"]))
            && ["format_note", "format_id"]
                .iter()
                .all(|k| !string(info, k).to_lowercase().contains("preview"))
    );
    Ok(Track {
        initial: None,
        checked: Instant::now(),
        meta,
        site: host(string(info, "webpage_url")),
        audio: Stream::from_format(audio, info)?,
        secondary: sources::secondary(info, audio),
        video,
        proxy: proxy.into(),
    })
}

pub async fn resolve(page: &str, proxy: &str) -> Result<Track> {
    ensure!(
        http(page),
        crate::i18n::text("некорректная ссылка на трек", "invalid track link")
    );
    parse_track(&one(page, proxy, false).await?, proxy)
}

pub(crate) async fn analysis_track(page: &str, proxy: &str) -> Result<Track> {
    ensure!(http(page), "invalid track link");
    let info = lookup_one(page, proxy, false, true).await?;
    let mut track = parse_track(&info, proxy)?;
    if matches!(string(&info, "protocol"), "http" | "https") && track.audio.url == info["url"] {
        track.meta["analysis_http"] = json!(true);
        track.meta["analysis_size"] = json!(info["filesize"].as_u64());
    }
    Ok(track)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_titles_use_only_the_file_name() {
        let page = "https://cdn.test/Звук_1-2.mp3?sig=secret/path#more";
        for field in ["url", "webpage_url"] {
            let track = metadata(&json!({field:page}));
            assert_eq!(track["url"], page);
            assert_eq!(track["title"], "Звук 1 2.mp3");
        }
        assert_eq!(
            metadata(&json!({"url":"https://a/b/#one/two"}))["title"],
            "b"
        );
        assert_eq!(
            metadata(&json!({"url":page,"title":"Track #1?"}))["title"],
            "Track #1?"
        );
    }

    #[tokio::test]
    async fn promotion_skips_the_background_backlog() {
        let pool = Semaphore::new(0);
        let (tx, rx) = tokio::sync::watch::channel(false);
        let mut waiting = std::pin::pin!(PRELOAD.scope(rx, background_permit(&pool)));
        assert!(futures_util::poll!(&mut waiting).is_pending());
        tx.send(true).unwrap();
        assert!(waiting.await.unwrap().is_none());
        assert!(
            URGENT
                .scope(None, background_permit(&pool))
                .await
                .unwrap()
                .is_none()
        );
    }
    #[tokio::test]
    async fn quick_lookup_keeps_clips_and_falls_back_to_playable_audio() {
        let audio = json!({"url":"https://cdn.test/a", "vcodec":"none", "acodec":"opus"});
        let video = json!({"url":"https://cdn.test/v", "vcodec":"avc1", "acodec":"none"});
        let both = json!({"requested_formats":[audio, video]});
        let complete = with_manifests(
            Ok(both.clone()),
            async { panic!("duplicate lookup") },
            "",
            true,
        )
        .await
        .unwrap();
        assert_eq!(complete, both);
        assert_eq!(
            with_manifests(
                Ok(audio.clone()),
                async { panic!("mix analysis requested video") },
                "",
                false
            )
            .await
            .unwrap(),
            audio
        );
        for partial in [&audio, &video] {
            assert_eq!(
                with_manifests(Ok(partial.clone()), async { Ok(both.clone()) }, "", true)
                    .await
                    .unwrap(),
                both
            );
        }
        assert_eq!(
            with_manifests(
                Ok(audio.clone()),
                async { anyhow::bail!("timeout") },
                "",
                true
            )
            .await
            .unwrap(),
            audio
        );
        assert!(
            with_manifests(
                Ok(audio),
                async { Err(Unavailable("rights".into()).into()) },
                "",
                true
            )
            .await
            .is_err()
        );
    }

    #[test]
    fn english_request_errors_keep_the_same_limits_and_hide_stream_urls() {
        let settings = json!({
            "language":"en",
            "music_sites":["youtube.com"],
            "music_min_likes":2
        });
        crate::i18n::activate(&settings);
        assert_eq!(query("Кино", &settings).unwrap(), "ytsearch1:Кино");
        let mut track = json!({"webpage_url":"https://youtube.com/watch?v=abc","like_count":1});
        assert_eq!(
            check(&track, &settings).unwrap_err().to_string(),
            "likes: 1, minimum 2"
        );
        track["like_count"] = json!(2);
        check(&track, &settings).unwrap();
        assert_eq!(
            sanitize("HTTP 403 https://cdn.test/song?signature=secret"),
            "HTTP 403 <link>"
        );
        crate::i18n::activate(&json!({"language":"ru"}));
    }

    #[test]
    fn only_a_format_error_needs_manifest_fallback() {
        let missing = extraction_error("ERROR: [youtube] Requested format is not available");
        assert!(missing_format(&missing));
        assert!(!connection_lost(&missing));
        for msg in [
            "YouTube не ответил вовремя",
            "YouTube timed out",
            "истекло время ожидания yt-dlp",
            "yt-dlp timed out",
            "нет данных от FFmpeg",
            "no data from FFmpeg",
            "[tls @ 123] IO error: Error number -138 occurred",
            "[tls @ 456] Error in the pull function.",
            "Stream ends prematurely at 1130496, should be 2265067",
        ] {
            let error = anyhow::anyhow!("{msg}");
            assert!(connection_lost(&error));
            assert!(!missing_format(&error));
        }
        let denied = anyhow::anyhow!("HTTP error 403 Forbidden");
        assert!(!connection_lost(&denied));
        assert!(!missing_format(&denied));
    }

    #[test]
    fn youtube_verification_hides_extractor_instructions() {
        for wording in ["you’re", "you're", "you are"] {
            let err = extraction_error(&format!(
                "ERROR: [youtube] abcdef12345: Sign in to confirm {wording} not a bot. Use --cookies-from-browser or --cookies. See https://example.test/"
            ));
            let notice = err.to_string();
            assert!(notice.starts_with("YouTube"), "{notice}");
            assert!(!notice.contains("cookies") && !notice.contains("abcdef12345"));
            assert!(!can_retry(&err) && !connection_lost(&err) && !err.is::<Unavailable>());
        }
        let warning = "WARNING: network error. ".repeat(24);
        let err = extraction_error(&format!(
            "{warning}\nERROR: [youtube] abcdef12345: Sign in to confirm you're not a bot"
        ));
        assert!(err.is::<YoutubeVerification>());
        for line in [
            "ERROR: [youtube] Sign in to confirm your age",
            "ERROR: [example] Sign in to confirm you're not a bot",
        ] {
            assert!(!extraction_error(line).is::<YoutubeVerification>());
        }
    }

    #[test]
    fn explicit_claim_is_final_but_network_failure_can_retry() {
        let err = extraction_error(
            "ERROR: [youtube] BclvXpOt-GO: Video unavailable. It was blocked due to the claimed content by WMG.",
        );
        assert!(err.is::<Unavailable>());
        assert!(err.to_string().contains("WMG"));
        assert!(
            !extraction_error("ERROR: [youtube] Video unavailable. Connection timed out")
                .is::<Unavailable>()
        );
    }
    #[test]
    fn restrict_orders_and_redirects() {
        let s = json!({"music_sites":["youtube.com","soundcloud.com"],"music_max_minutes":10,"music_min_views":50,"music_min_likes":2});
        assert_eq!(query("  Кино  песня ", &s).unwrap(), "ytsearch1:Кино песня");
        assert_eq!(
            query("on.soundcloud.com/abc/ спасибо", &s).unwrap(),
            "https://on.soundcloud.com/abc/"
        );
        for url in [
            "",
            "http://127.0.0.1/x",
            "https://notyoutube.com",
            "rutube.ru/video/abc/",
            "https://vkvideo.ru/clip",
            "https://soundcloud.com.example.org/song",
            "https://youtube.com.evil.com/x",
            "file://youtube.com/video",
        ] {
            assert!(query(url, &s).is_err());
        }
        let info = json!({"webpage_url":"https://music.youtube.com/watch","duration":600,"view_count":50,"like_count":2});
        check(&info, &s).unwrap();
        for (k, v) in [
            ("webpage_url", json!("https://elsewhere.com")),
            ("duration", json!(601)),
            ("view_count", json!(49)),
            ("like_count", Value::Null),
            ("is_live", json!(true)),
        ] {
            let mut bad = info.clone();
            bad[k] = v;
            assert!(check(&bad, &s).is_err());
        }
    }
    #[test]
    fn prefer_high_resolution_art_and_preserve_unlisted_originals() {
        let mut e = json!({"thumbnail":"small", "thumbnails":[
            {"url":"large", "width":1280}, {"url":"small", "width":120}
        ]});
        assert_eq!(metadata(&e)["thumbnail"], "large");
        e["thumbnail"] = json!("original");
        assert_eq!(metadata(&e)["thumbnail"], "original");
        e["thumbnail"] = Value::Null;
        assert_eq!(metadata(&e)["thumbnail"], "large");
    }

    #[test]
    fn split_or_muxed_formats() {
        let a = json!({"url":"https://a","vcodec":"none","acodec":"opus"});
        let v = json!({"url":"https://v","acodec":"none","vcodec":"avc1"});
        let t = parse_track(&json!({"requested_formats":[v,a]}), "").unwrap();
        assert_eq!(t.audio.url, "https://a");
        assert_eq!(t.video.unwrap().url, "https://v");
        assert!(parse_track(&a, "").unwrap().video.is_none());
        let mux = parse_track(&json!({"url":"https://mux"}), "").unwrap();
        assert_eq!(mux.audio.url, mux.video.unwrap().url);
        let incomplete = json!({"url":"https://v","vcodec":"avc1"});
        let t = parse_track(&json!({"requested_formats":[incomplete,a]}), "").unwrap();
        assert_eq!(t.audio.url, "https://a");
        assert!(parse_track(&incomplete, "").is_err());
    }
}
