//! One request policy per resolved resource. Neither the engine nor a background
//! retry ever reopens a cookie file or consults mutable account settings.
use std::fs::File;
use std::io::Read;
use std::sync::Arc;

use alhazen_core::{
    backend::Registry,
    demux::{self, Demuxer},
    Error, Player, PlayerConfig, Source,
};

use url::Url;

use super::{NetworkPlaybackOpts, PlayerError};

pub(super) mod probe;
mod stream;
#[cfg(test)]
mod tests;

const MAX_FILE: u64 = 4 << 20;
const MAX_COOKIE_BYTES: usize = 8192;

struct Cookie {
    path: String,
    pair: String,
    expires: u64,
}

struct Policy {
    origin: url::Origin,
    referrer: Option<String>,
    user_agent: Option<String>,
    cookies: Vec<Cookie>,
}

fn http_url(raw: &str) -> Option<Url> {
    if raw.len() > 4096 || raw.chars().any(char::is_control) {
        return None;
    }
    let url = Url::parse(raw).ok()?;
    (matches!(url.scheme(), "https" | "http")
        && url.username().is_empty()
        && url.password().is_none())
    .then_some(url)
}

fn referrer(raw: &str, target: &Url) -> Option<String> {
    let mut url = http_url(raw)?;
    if url.scheme() == "https" && target.scheme() != "https" {
        return None;
    }
    // Page URLs can contain private search terms, authorization codes or signatures.
    url.set_fragment(None);
    url.set_query(None);
    if url.origin() != target.origin() {
        url.set_path("/");
    }
    (url.as_str().len() <= 4096).then(|| url.into())
}

fn read_jar(options: &NetworkPlaybackOpts) -> Result<String, PlayerError> {
    let Some(path) = options.cookies_file.as_ref() else {
        return Ok(String::new());
    };
    let invalid = || PlayerError::load(Some("online session file unavailable"));
    let file = File::open(path).map_err(|_| invalid())?;
    let metadata = file.metadata().map_err(|_| invalid())?;
    if !metadata.is_file() || !(1..=MAX_FILE).contains(&metadata.len()) {
        return Err(invalid());
    }
    let mut text = String::new();
    file.take(MAX_FILE + 1)
        .read_to_string(&mut text)
        .map_err(|_| invalid())?;
    if text.len() as u64 != metadata.len() {
        return Err(invalid());
    }
    Ok(text)
}

fn in_domain(host: &str, domain: &str) -> bool {
    host == domain || host.strip_suffix(domain).is_some_and(|s| s.ends_with('.'))
}

fn parse_cookie(line: &str, host: &str, secure: bool) -> Option<Cookie> {
    let line = line.strip_prefix("#HttpOnly_").unwrap_or(line);
    if line.starts_with('#') || line.len() > MAX_COOKIE_BYTES {
        return None;
    }
    let mut fields = line.split('\t');
    let domain = fields.next()?;
    let domain = domain
        .strip_prefix('.')
        .unwrap_or(domain)
        .to_ascii_lowercase();
    let applies = match fields.next()? {
        "TRUE" => in_domain(host, &domain),
        "FALSE" => host == domain,
        _ => false,
    };
    let path = fields.next()?;
    let https_only = match fields.next()? {
        "TRUE" => true,
        "FALSE" => false,
        _ => return None,
    };
    let expires = fields.next()?.parse().ok()?;
    let name = fields.next()?;
    let value = fields.next()?;
    if !applies
        || domain.is_empty()
        || (https_only && !secure)
        || !path.starts_with('/')
        || fields.next().is_some()
        || name.is_empty()
        || !name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&c))
        || !value
            .bytes()
            .all(|c| c.is_ascii_graphic() && !matches!(c, b';' | b',' | b'"' | b'\\'))
    {
        return None;
    }
    Some(Cookie {
        path: path.into(),
        pair: format!("{name}={value}"),
        expires,
    })
}

fn matches_path(path: &str, prefix: &str) -> bool {
    path.strip_prefix(prefix)
        .is_some_and(|rest| rest.is_empty() || prefix.ends_with('/') || rest.starts_with('/'))
}

impl Policy {
    fn new(
        target: &Url,
        page: Option<&Url>,
        ref_hint: Option<&str>,
        agent: Option<&str>,
        jar: &str,
    ) -> Self {
        let user_agent = agent
            .filter(|v| {
                !v.trim().is_empty()
                    && v.len() <= 1024
                    && v.bytes().all(|c| c == b' ' || c.is_ascii_graphic())
            })
            .map(str::to_owned);
        let referrer = ref_hint
            .and_then(|s| referrer(s, target))
            .or_else(|| page.and_then(|p| referrer(p.as_str(), target)));
        // A resolver can name arbitrary CDN hosts. Never attach unrelated account
        // cookies, even if another row of the imported file matches that CDN.
        let mut cookies = Vec::new();
        if let Some((page, host)) = page.zip(target.host_str()) {
            let same_site = page.host_str().is_some_and(|parent| {
                host == parent || (page.domain().is_some() && in_domain(host, parent))
            });
            if same_site
                && (target.scheme() == "https" && page.scheme() == "https"
                    || (target.origin() == page.origin()
                        && host
                            .parse::<std::net::IpAddr>()
                            .is_ok_and(|ip| ip.is_loopback())))
            {
                cookies.extend(
                    jar.lines()
                        .filter_map(|line| parse_cookie(line, host, target.scheme() == "https")),
                );
                cookies.sort_by_key(|cookie| std::cmp::Reverse(cookie.path.len()));
            }
        }
        Self {
            origin: target.origin(),
            referrer,
            user_agent,
            cookies,
        }
    }

    fn cookie_header(&self, url: &Url, now: u64) -> Option<String> {
        if self.origin != url.origin() {
            return None;
        }
        let mut header = String::new();
        for cookie in &self.cookies {
            if (cookie.expires == 0 || cookie.expires > now)
                && matches_path(url.path(), &cookie.path)
            {
                if !header.is_empty() {
                    header.push_str("; ");
                }
                header.push_str(&cookie.pair);
                if header.len() > MAX_COOKIE_BYTES {
                    return None;
                }
            }
        }
        (!header.is_empty()).then_some(header)
    }
}

pub(super) fn direct_http(source: Source) -> Result<Url, PlayerError> {
    match source {
        Source::Http(url) if url.username().is_empty() && url.password().is_none() => Ok(url),
        _ => Err(PlayerError::unsupported(Some("expected direct HTTP media"))),
    }
}

pub(super) struct Direct {
    url: Url,
    policy: Arc<Policy>,
}

impl Direct {
    pub(super) fn demuxer(
        self,
        registry: &Registry,
    ) -> alhazen_core::Result<(Box<dyn Demuxer>, bool)> {
        let mut input = stream::Stream::open(self.url.clone(), self.policy)?;
        let seekable = input.is_seekable();
        let format = demux::probe(input.as_mut())?.ok_or(Error::UnsupportedContainer)?;
        let demuxer = registry.open_demuxer(&Source::Http(self.url), format, input, None)?;
        Ok((demuxer, seekable))
    }
}

pub(super) fn open(
    source: Source,
    audio_url: Option<&str>,
    options: NetworkPlaybackOpts,
    mut config: PlayerConfig,
) -> Result<Player, PlayerError> {
    let deadline = std::time::Instant::now() + crate::service::REMOTE_DEMUX_TIMEOUT;
    let (send, recv) = std::sync::mpsc::channel();
    let unavailable = |_| PlayerError::load(Some("remote media unavailable"));
    if let Source::Adaptive(url) = &source {
        if audio_url.is_some()
            || !url.username().is_empty()
            || url.password().is_some()
            || !url.path().to_ascii_lowercase().ends_with(".m3u8")
        {
            return Err(PlayerError::unsupported(None));
        }
        // Adaptive downloads remain inside Alhazen. Never apply a direct
        // resource's session to a playlist's arbitrary child URLs.
        probe::launch(send, move || {
            Player::open(source, config).map_err(unavailable)
        })?;
        return probe::receive(&recv, deadline);
    }

    let video = direct_http(source)?;
    let page = options.page_url.as_deref().and_then(http_url);
    let jar = read_jar(&options)?;
    let resource = |url: Url, referrer: Option<&str>, agent: Option<&str>| {
        let policy = Policy::new(&url, page.as_ref(), referrer, agent, &jar);
        Direct {
            url,
            policy: Arc::new(policy),
        }
    };
    let video = resource(
        video,
        options.referrer.as_deref(),
        options.user_agent.as_deref(),
    );
    let registry = config
        .registry
        .get_or_insert_with(|| {
            Arc::new(Registry::with_options(
                &config.ffmpeg,
                config.prefer_hardware,
            ))
        })
        .clone();
    if let Some(audio_url) = audio_url {
        let audio =
            direct_http(Source::parse(audio_url).map_err(|_| PlayerError::unsupported(None))?)?;
        if video.url == audio {
            return Err(PlayerError::unsupported(Some("identical split inputs")));
        }
        let audio = resource(
            audio,
            options.audio_referrer.as_deref(),
            options.audio_user_agent.as_deref(),
        );
        return super::split::open(video, audio, &registry, config);
    }

    probe::launch(send, move || {
        let (demuxer, seekable) = video.demuxer(&registry).map_err(unavailable)?;
        Player::open_with_demuxer(demuxer, seekable, config).map_err(unavailable)
    })?;
    probe::receive(&recv, deadline)
}
