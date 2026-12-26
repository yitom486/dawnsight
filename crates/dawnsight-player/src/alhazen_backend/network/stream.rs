//! A seekable, streaming Alhazen input for resolved direct URLs. Requests
//! are rebuilt on every redirect and range read. No local HTTP proxy, no
//! rewrites of the signed query string, no complete download in memory.
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use alhazen_core::source::MediaSource;
use ureq::http::HeaderValue;
use url::Url;

use super::Policy;

const WINDOW: usize = 256 * 1024;
const MAX_REDIRECTS: usize = 5;

struct Resource {
    url: Url,
    policy: Arc<Policy>,
    agent: ureq::Agent,
}

struct Response {
    body: BufReader<io::Take<ureq::BodyReader<'static>>>,
    len: Option<u64>,
    seekable: bool,
}

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid media response")
}

fn sensitive(value: &str) -> io::Result<HeaderValue> {
    let mut value = HeaderValue::from_str(value).map_err(|_| invalid())?;
    value.set_sensitive(true);
    Ok(value)
}

fn range_bounds(header: &str, from: u64, size: Option<u64>) -> io::Result<(Option<u64>, u64)> {
    let number = |s: &str| s.parse::<u64>().map_err(|_| invalid());
    let (range, total) = header
        .strip_prefix("bytes ")
        .and_then(|s| s.split_once('/'))
        .ok_or_else(invalid)?;
    let (start, end) = range.split_once('-').ok_or_else(invalid)?;
    let end = number(end)?;
    let total = (total != "*").then(|| number(total)).transpose()?;
    let count = end
        .checked_sub(from)
        .and_then(|n| n.checked_add(1))
        .ok_or_else(invalid)?;
    if number(start)? != from || total.is_some_and(|n| n <= end) || size.is_some_and(|n| n != count)
    {
        return Err(invalid());
    }
    Ok((total, count))
}

impl Resource {
    fn request(&self, from: u64) -> io::Result<Response> {
        let mut url = self.url.clone();
        for _ in 0..=MAX_REDIRECTS {
            let mut req = self
                .agent
                .get(url.as_str())
                .header("Accept-Encoding", "identity")
                .header("Range", format!("bytes={from}-"));
            if url.origin() == self.policy.origin {
                if let Some(agent) = &self.policy.user_agent {
                    req = req.header("User-Agent", sensitive(agent)?);
                }
                if let Some(page) = &self.policy.referrer {
                    req = req.header("Referer", sensitive(page)?);
                }
                if let Ok(now) = SystemTime::now().duration_since(UNIX_EPOCH) {
                    if let Some(cookie) = self.policy.cookie_header(&url, now.as_secs()) {
                        req = req.header("Cookie", sensitive(&cookie)?);
                    }
                }
            }
            let resp = req
                .call()
                .map_err(|_| io::Error::other("media request failed"))?;
            let header = |name| resp.headers().get(name).and_then(|h| h.to_str().ok());
            let status = resp.status().as_u16();
            if matches!(status, 301 | 302 | 303 | 307 | 308) {
                let next = url
                    .join(header("location").ok_or_else(invalid)?)
                    .map_err(|_| invalid())?;
                if !matches!(next.scheme(), "http" | "https")
                    || !next.username().is_empty()
                    || next.password().is_some()
                    || (url.scheme() == "https" && next.scheme() != "https")
                {
                    return Err(invalid());
                }
                url = next;
                continue;
            }
            if header("content-encoding").is_some_and(|v| !v.eq_ignore_ascii_case("identity")) {
                return Err(invalid());
            }
            let size = header("content-length")
                .map(str::parse)
                .transpose()
                .map_err(|_| invalid())?;
            let (len, seekable, limit) = match status {
                206 => {
                    let (total, count) =
                        range_bounds(header("content-range").ok_or_else(invalid)?, from, size)?;
                    (total, true, count)
                }
                200 if from == 0 => (
                    size,
                    header("accept-ranges").is_some_and(|v| v.eq_ignore_ascii_case("bytes")),
                    size.unwrap_or(u64::MAX),
                ),
                _ => return Err(invalid()),
            };
            // A chunked response can omit Content-Length. Do not let a server
            // append bytes past this range and silently shift later reads.
            let body =
                BufReader::with_capacity(64 * 1024, resp.into_body().into_reader().take(limit));
            return Ok(Response {
                body,
                len,
                seekable,
            });
        }
        Err(invalid())
    }
}

pub(super) struct Stream {
    source: Arc<Resource>,
    response: Response,
    position: u64,
    cursor: u64,
    // Demux probing rewinds even on servers which ignore Range.
    head: Vec<u8>,
}

impl Stream {
    pub(super) fn open(url: Url, policy: Arc<Policy>) -> io::Result<Box<dyn MediaSource>> {
        let agent = ureq::Agent::config_builder()
            .max_redirects(0)
            .timeout_connect(Some(Duration::from_secs(6)))
            .timeout_recv_response(Some(Duration::from_secs(10)))
            .timeout_recv_body(Some(Duration::from_secs(12)))
            .build()
            .new_agent();
        Self::start(Arc::new(Resource { url, policy, agent }))
    }

    fn start(source: Arc<Resource>) -> io::Result<Box<dyn MediaSource>> {
        let response = source.request(0)?;
        Ok(Box::new(Self {
            source,
            response,
            position: 0,
            cursor: 0,
            head: Vec::new(),
        }))
    }

    fn reconnect(&mut self) -> io::Result<()> {
        let next = self.source.request(self.position)?;
        if !next.seekable || self.response.len.is_some() && next.len != self.response.len {
            return Err(invalid());
        }
        self.response = next;
        self.cursor = self.position;
        Ok(())
    }
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() || self.response.len.is_some_and(|len| self.position >= len) {
            return Ok(0);
        }
        if self.position < self.head.len() as u64 {
            let start = self.position as usize;
            let n = buf.len().min(self.head.len() - start);
            buf[..n].copy_from_slice(&self.head[start..start + n]);
            self.position += n as u64;
            return Ok(n);
        }
        if self.cursor != self.position {
            self.reconnect()?;
        }
        for attempt in 0..3 {
            match self.response.body.read(buf) {
                Ok(0) if self.response.len.is_some() => {}
                Ok(n) => {
                    if self.head.len() as u64 == self.cursor && self.head.len() < WINDOW {
                        self.head
                            .extend_from_slice(&buf[..n.min(WINDOW - self.head.len())]);
                    }
                    self.cursor += n as u64;
                    self.position = self.cursor;
                    return Ok(n);
                }
                Err(_) => {}
            }
            if !self.is_seekable() || attempt == 2 {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "incomplete media response",
                ));
            }
            self.reconnect()?;
        }
        Err(invalid())
    }
}

impl Seek for Stream {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let target = match pos {
            SeekFrom::Start(at) => at,
            SeekFrom::Current(delta) => self
                .position
                .checked_add_signed(delta)
                .ok_or_else(invalid)?,
            SeekFrom::End(delta) => self
                .response
                .len
                .and_then(|len| len.checked_add_signed(delta))
                .ok_or_else(invalid)?,
        };
        if target == self.position {
            return Ok(target);
        }
        // Skip short forward gaps in the same response. Do not turn a
        // maliciously large offset on a non-range server into a full download.
        if target > self.cursor && target - self.cursor <= WINDOW as u64 {
            self.position = self.cursor;
            let gap = target - self.cursor;
            if io::copy(&mut self.by_ref().take(gap), &mut io::sink())? != gap {
                return Err(invalid());
            }
        } else if !self.is_seekable()
            && !(target <= self.cursor && self.cursor == self.head.len() as u64)
        {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "media is not seekable",
            ));
        }
        self.position = target;
        Ok(target)
    }
}

impl MediaSource for Stream {
    fn byte_len(&self) -> Option<u64> {
        self.response.len
    }
    fn is_seekable(&self) -> bool {
        self.response.seekable
    }
    fn is_live(&self) -> bool {
        false
    }
    fn description(&self) -> String {
        "online media".to_owned()
    }
    fn reopen(&self) -> Option<Box<dyn MediaSource>> {
        if !self.is_seekable() {
            return None;
        }
        Self::start(self.source.clone()).ok()
    }
}
