//! The resolver may include arbitrary site credentials. Only these two
//! transport hints are needed, and neither belongs in IPC or diagnostics.

#[derive(Clone, Default)]
pub struct PlaybackHeaders {
    pub user_agent: Option<String>,
    pub referrer: Option<String>,
}

impl std::fmt::Debug for PlaybackHeaders {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("PlaybackHeaders { .. }")
    }
}

fn printable(input: &str, limit: usize) -> Option<&str> {
    if input.len() > limit || !input.bytes().all(|b| (b' '..=b'~').contains(&b)) {
        return None;
    }
    let value = input.trim();
    (!value.is_empty()).then_some(value)
}

fn referrer(input: &str) -> Option<String> {
    let value = printable(input, 4096)?.split('#').next()?;
    let uri = value.parse::<ureq::http::Uri>().ok()?;
    if !matches!(uri.scheme_str(), Some("http" | "https"))
        || uri.authority()?.as_str().contains('@')
        || uri.host()?.is_empty()
        || value.contains('\\')
    {
        return None;
    }
    Some(value.to_string())
}

impl PlaybackHeaders {
    pub(crate) fn from_json(map: Option<&serde_json::Value>) -> Self {
        let Some(map) = map.and_then(serde_json::Value::as_object) else {
            return Self::default();
        };
        let field = |key: &str| {
            let mut matched = map
                .iter()
                .filter(|(name, _)| name.eq_ignore_ascii_case(key));
            let value = matched.next()?.1.as_str()?;
            matched.next().is_none().then_some(value)
        };
        Self {
            user_agent: field("User-Agent")
                .and_then(|s| printable(s, 1024))
                .map(str::to_string),
            referrer: field("Referer").and_then(referrer),
        }
    }

    pub(crate) fn inherit(mut self, defaults: &Self) -> Self {
        self.user_agent = self.user_agent.or_else(|| defaults.user_agent.clone());
        self.referrer = self.referrer.or_else(|| defaults.referrer.clone());
        self
    }

    pub(crate) fn for_page(&self, page: &str) -> Self {
        let mut headers = self.clone();
        if headers.referrer.is_none() {
            // A user-entered page URL may carry a signed query or fragment.
            headers.referrer = referrer(page).map(|mut url| {
                if let Some(pos) = url.find('?') {
                    url.truncate(pos);
                }
                url
            });
        }
        headers
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn reject_ambiguous_values_control_bytes_and_non_web_origins() {
        for invalid in [
            "x\r\nCookie: secret",
            "a\0",
            "a\t",
            "a\u{7f}",
            " ",
            &"a".repeat(1025),
        ] {
            let h = PlaybackHeaders::from_json(Some(&json!({"USER-AGENT": invalid})));
            assert!(h.user_agent.is_none());
        }
        for invalid in [
            "file:///private",
            "https://user:pass@site/a",
            "https://site/\n",
            "https://site\\path",
            &format!("https://site/{}", "a".repeat(4096)),
        ] {
            let h = PlaybackHeaders::from_json(Some(&json!({"rEfErEr": invalid})));
            assert!(h.referrer.is_none());
        }
        let h = PlaybackHeaders::from_json(Some(
            &json!({"User-Agent":"one","user-agent":"two","Referer":1}),
        ));
        assert!(h.user_agent.is_none());
        assert!(h.referrer.is_none());
    }

    #[test]
    fn page_fallback_discards_private_query_and_fragment() {
        let h = PlaybackHeaders::default().for_page("https://site/watch?sig=secret#more");
        assert_eq!(h.referrer.as_deref(), Some("https://site/watch"));
        assert!(PlaybackHeaders::default()
            .for_page("https://u:p@site/")
            .referrer
            .is_none());
    }
}
