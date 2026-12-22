//! Small, seekable view over the start and end of one HTTP object.
//! A read in the missing middle must fail, never silently supply zeros.
use parking_lot::Mutex;
use reqwest::{Client, StatusCode, header::*};
use std::{
    io::{self, Read, Seek, SeekFrom},
    time::Duration,
};
use symphonia::core::io::MediaSource;

#[derive(Default)]
pub(super) struct Pool(Mutex<Option<(String, Client)>>);

impl Pool {
    fn client(&self, proxy: &str) -> Option<Client> {
        let mut current = self.0.lock();
        if let Some((route, client)) = current.as_ref()
            && route == proxy
        {
            return Some(client.clone());
        }
        let mut config = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .pool_max_idle_per_host(4)
            .pool_idle_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(5));
        if !proxy.is_empty() {
            config = config.proxy(reqwest::Proxy::all(proxy).ok()?);
        }
        let client = config.build().ok()?;
        *current = Some((proxy.into(), client.clone()));
        Some(client)
    }

    pub(super) async fn fetch(
        &self,
        url: &str,
        headers: &str,
        proxy: &str,
        seconds: f64,
        size: Option<u64>,
        wav: bool,
    ) -> Option<Parts> {
        let client = self.client(proxy)?;
        let mut extra = HeaderMap::new();
        for line in headers.lines() {
            let (name, value) = line.split_once(':')?;
            let name = HeaderName::from_bytes(name.as_bytes()).ok()?;
            if !matches!(
                name,
                HOST | CONTENT_LENGTH
                    | RANGE
                    | IF_RANGE
                    | ACCEPT_ENCODING
                    | TRANSFER_ENCODING
                    | CONNECTION
                    | PROXY_AUTHORIZATION
            ) {
                extra.insert(name, HeaderValue::from_str(value.trim()).ok()?);
            }
        }
        let edge = if wav && seconds > 0. {
            5 * 1024 * 1024
        } else if let Some(len) = size
            && seconds > 48.
        {
            // Cover the 24 s window and up to one extra DASH segment.
            ((len as f64 * 35. / seconds) as u64 + 32768).clamp(320 * 1024, 768 * 1024)
        } else {
            768 * 1024
        };
        let size = size.filter(|&s| s > 0);
        let short = seconds > 0. && seconds <= 48.;
        let single = short || size.is_some_and(|s| s <= edge * 2);
        let prefix = if single { 2 * edge } else { edge };
        let get = async |suffix: bool, total: Option<u64>| {
            let (range, limit) = if suffix {
                (
                    match total {
                        Some(n) => format!("bytes={}-{}", n.saturating_sub(edge), n - 1),
                        None => format!("bytes=-{edge}"),
                    },
                    edge,
                )
            } else {
                (
                    format!("bytes=0-{}", total.unwrap_or(prefix).min(prefix) - 1),
                    prefix,
                )
            };
            let response = client
                .get(url)
                .headers(extra.clone())
                .header(ACCEPT_ENCODING, "identity")
                .header(RANGE, range)
                .send()
                .await
                .ok()?;
            let part = read(response, suffix, limit).await?;
            if total.is_some_and(|n| n != part.len) {
                return None;
            }
            Some(part)
        };
        let (first, last) = if seconds > 48. && !single {
            tokio::join!(get(false, size), get(true, size))
        } else {
            let first = get(false, size).await?;
            let last = if !single && first.len > first.data.len() as u64 {
                get(true, Some(first.len)).await
            } else {
                None
            };
            (Some(first), last)
        };
        let first = first?;
        let len = first.len;
        let tail = if len == first.data.len() as u64 {
            Vec::new()
        } else {
            let last = last?;
            if len != last.len || first.tag != last.tag {
                return None;
            }
            let overlap = (first.data.len() + last.data.len()).saturating_sub(len as usize);
            if overlap > 0 && first.data[first.data.len() - overlap..] != last.data[..overlap] {
                return None;
            }
            last.data
        };
        Some(Parts {
            head: first.data,
            tail,
            len,
            pos: 0,
        })
    }
}

struct Part {
    len: u64,
    tag: Option<HeaderValue>,
    data: Vec<u8>,
}

async fn read(mut response: reqwest::Response, suffix: bool, limit: u64) -> Option<Part> {
    let headers = response.headers();
    if headers
        .get(CONTENT_ENCODING)
        .is_some_and(|v| v != "identity")
    {
        return None;
    }
    let tag = headers
        .get(ETAG)
        .or_else(|| headers.get(LAST_MODIFIED))
        .cloned();
    let (total, expected) = match response.status() {
        StatusCode::OK if !suffix && !headers.contains_key(CONTENT_RANGE) => {
            (None, response.content_length())
        }
        StatusCode::PARTIAL_CONTENT => {
            let value = headers
                .get(CONTENT_RANGE)?
                .to_str()
                .ok()?
                .strip_prefix("bytes ")?;
            let (bounds, len) = value.split_once('/')?;
            let (start, end) = bounds.split_once('-')?;
            let (start, end, len) = (
                start.parse::<u64>().ok()?,
                end.parse::<u64>().ok()?,
                len.parse::<u64>().ok()?,
            );
            if len == 0 || len > i64::MAX as u64 || end >= len || start > end {
                return None;
            }
            let n = len.min(limit);
            let offset = if suffix { len - n } else { 0 };
            if start != offset || end + 1 != offset + n {
                return None;
            }
            (Some(len), Some(n))
        }
        _ => return None,
    };
    if expected.is_some_and(|n| n > limit) {
        return None;
    }
    let mut data = Vec::with_capacity(expected.unwrap_or(0) as usize);
    while let Some(bytes) = response.chunk().await.ok()? {
        if data.len() + bytes.len() > limit as usize {
            return None;
        }
        data.extend_from_slice(&bytes);
    }
    let n = data.len() as u64;
    if n == 0 || expected.is_some_and(|size| size != n) {
        return None;
    }
    Some(Part {
        len: total.unwrap_or(n),
        tag,
        data,
    })
}

pub(super) struct Parts {
    pub(super) head: Vec<u8>,
    pub(super) tail: Vec<u8>,
    pub(super) len: u64,
    pub(super) pos: u64,
}

impl MediaSource for Parts {
    fn is_seekable(&self) -> bool {
        true
    }
    fn byte_len(&self) -> Option<u64> {
        Some(self.len)
    }
}

impl Read for Parts {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.pos >= self.len || buf.is_empty() {
            return Ok(0);
        }
        let tail_start = self.len - self.tail.len() as u64;
        let mut bytes = if self.pos < self.head.len() as u64 {
            &self.head[self.pos as usize..]
        } else if self.pos >= tail_start {
            &self.tail[(self.pos - tail_start) as usize..]
        } else {
            return Err(io::Error::other("outside analysis windows"));
        };
        let n = bytes.read(buf)?;
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for Parts {
    fn seek(&mut self, from: SeekFrom) -> io::Result<u64> {
        self.pos = match from {
            SeekFrom::Start(pos) => Some(pos),
            SeekFrom::End(delta) => self.len.checked_add_signed(delta),
            SeekFrom::Current(delta) => self.pos.checked_add_signed(delta),
        }
        .ok_or(io::ErrorKind::InvalidInput)?;
        Ok(self.pos)
    }
}
