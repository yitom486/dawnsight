//! A separate, short-lived MCP input. No paths, timestamps, database handles,
//! hidden cues or host proof. The server reopens it on every call for revocation.
use super::*;
use std::io::{self, Read};

type Episode = (u32, u32);
const MAX_BYTES: u64 = 32 * 1024 * 1024;
const INVALID: &str = "已看台词查询参数无效";
const EXPIRED: &str = "本次已看台词查询已失效";

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WatchedCatalog {
    lines: Vec<Line>,
}

#[derive(Serialize, Deserialize)]
struct Line {
    // Ordinal within a single episode, private to the context lookup.
    span: usize,
    cue: Quote,
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Quote {
    #[serde(rename = "ref")]
    key: String,
    quote: String,
    after_anchor: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    season: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    episode: Option<u32>,
}

#[derive(Serialize)]
struct SearchHit<'a> {
    #[serde(flatten)]
    cue: &'a Quote,
    #[serde(skip_serializing_if = "Option::is_none")]
    before: Option<Vec<&'a Quote>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    after: Option<Vec<&'a Quote>>,
}

impl WatchedOffer {
    pub fn catalog(&mut self) -> Result<WatchedCatalog, Reason> {
        let mut catalog = WatchedCatalog::default();
        catalog.append(self, None)?;
        Ok(catalog)
    }
}

impl WatchedCatalog {
    pub(super) fn append(
        &mut self,
        offer: &mut WatchedOffer,
        series: Option<(Episode, Episode)>,
    ) -> Result<(), Reason> {
        let mut cues = offer.visible.take().ok_or(Reason::Unauthorized)?;
        let (_, coverage) = offer.turn.watched.as_ref().ok_or(Reason::Unauthorized)?;
        let initial: HashMap<_, _> = offer
            .turn
            .entries
            .iter()
            .filter_map(|(key, entry)| {
                if let Proof::Dialogue(c) = &entry.proof {
                    Some(((c.start_ms, c.end_ms, c.text.as_str()), key))
                } else {
                    None
                }
            })
            .collect();
        cues.sort_by_key(|c| (c.start_ms, c.end_ms));
        let (season, episode) = series.map(|(ep, _)| ep).unzip();
        for c in cues {
            let span = coverage
                .intervals()
                .partition_point(|&(a, _)| a <= c.start_ms);
            let after_anchor =
                series.map_or(offer.turn.cue_after_focus(c.end_ms), |(ep, current)| {
                    ep > current || (ep == current && offer.turn.cue_after_focus(c.end_ms))
                });
            let quote = crate::evidence::preview(&c.text).0.to_owned();
            let key = if let Some(key) = initial.get(&(c.start_ms, c.end_ms, c.text.as_str())) {
                (*key).clone()
            } else {
                // Neither a discarded quota slot nor a neighboring index is a valid handle.
                let mut bytes = [0u8; 16];
                getrandom::fill(&mut bytes).map_err(|_| Reason::Unavailable)?;
                let nonce = u128::from_le_bytes(bytes);
                let key = format!("w-{nonce:032x}");
                if offer.extra.insert(key.clone(), c).is_some() {
                    return Err(Reason::Unavailable);
                }
                key
            };
            self.lines.push(Line {
                span,
                cue: Quote {
                    key,
                    quote,
                    after_anchor,
                    season,
                    episode,
                },
            });
        }
        Ok(())
    }

    pub fn write(self, root: &Path) -> io::Result<std::path::PathBuf> {
        let path = crate::snapshot_path_for_cwd(root);
        let data = serde_json::to_vec(&self)?;
        if data.len() as u64 > MAX_BYTES {
            return Err(io::Error::other("watched catalog too large"));
        }
        std::fs::create_dir_all(
            path.parent()
                .ok_or_else(|| io::Error::other("missing directory"))?,
        )?;
        std::fs::write(&path, data)?;
        Ok(path)
    }

    fn load() -> Result<Self, String> {
        let path = std::env::var_os(crate::CONTEXT_FILE_ENV).ok_or(EXPIRED)?;
        let file = std::fs::File::open(path).map_err(|_| EXPIRED)?;
        let mut bytes = Vec::new();
        file.take(MAX_BYTES + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| EXPIRED)?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(EXPIRED.into());
        }
        serde_json::from_slice(&bytes).map_err(|_| EXPIRED.into())
    }

    pub(crate) fn call(
        name: &str,
        args: Value,
        cancelled: impl Fn() -> bool,
    ) -> Result<Value, String> {
        let catalog = Self::load()?;
        if name == TOOL_WATCHED_FRAME {
            let request: super::frames::FrameRequest =
                serde_json::from_value(args).map_err(|_| INVALID)?;
            if request.key.is_empty()
                || request.key.len() > 128
                || !catalog.lines.iter().any(|l| l.cue.key == request.key)
            {
                return Err(INVALID.into());
            }
            return super::frames::request(request, cancelled);
        }
        let result = catalog.lookup(name, args)?;
        crate::tools::text_result(&result)
    }

    /// Never bridge a viewing gap, even if a later span has the same ordinal
    /// in a different episode. Both lookup paths use the same boundary.
    fn neighbors(&self, i: usize, radius: usize) -> std::ops::Range<usize> {
        let center = &self.lines[i];
        let same = |line: &Line| {
            line.span == center.span
                && line.cue.season == center.cue.season
                && line.cue.episode == center.cue.episode
        };
        let mut start = i;
        let mut end = i + 1;
        while start > i.saturating_sub(radius) && same(&self.lines[start - 1]) {
            start -= 1;
        }
        while end < self.lines.len().min(i + 1 + radius) && same(&self.lines[end]) {
            end += 1;
        }
        start..end
    }

    fn quotes(&self, range: std::ops::Range<usize>) -> Vec<&Quote> {
        self.lines[range].iter().map(|line| &line.cue).collect()
    }

    /// Pure query over this frozen catalog. The stdio handler separately
    /// checks permissions and reloads the revocable snapshot on each call.
    pub fn lookup(&self, name: &str, args: Value) -> Result<Value, String> {
        match name {
            TOOL_SEARCH_WATCHED => {
                let Search {
                    query,
                    season,
                    episode,
                    offset,
                    limit,
                    context_lines,
                } = serde_json::from_value(args).map_err(|_| INVALID)?;
                let limit = limit.unwrap_or(12);
                let query = query.trim().to_lowercase();
                if !(1..=24).contains(&limit)
                    || query.chars().count() > 120
                    || context_lines > WATCHED_SEARCH_MAX_CONTEXT_LINES
                    || (context_lines != 0 && query.is_empty())
                {
                    return Err(INVALID.into());
                }
                // Count all authorized hits, retaining only the requested page.
                let mut total = 0;
                let mut cues = Vec::with_capacity(limit);
                for (i, line) in self.lines.iter().enumerate().filter(|(_, line)| {
                    let c = &line.cue;
                    season.is_none_or(|s| Some(s) == c.season)
                        && episode.is_none_or(|e| Some(e) == c.episode)
                        && (query.is_empty() || c.quote.to_lowercase().contains(&query))
                }) {
                    if total >= offset && cues.len() < limit {
                        let range = (context_lines > 0).then(|| self.neighbors(i, context_lines));
                        cues.push(SearchHit {
                            cue: &line.cue,
                            before: range.as_ref().map(|r| self.quotes(r.start..i)),
                            after: range.map(|r| self.quotes(i + 1..r.end)),
                        });
                    }
                    total += 1;
                }
                let next = offset
                    .checked_add(cues.len())
                    .filter(|&end| !cues.is_empty() && end < total);
                Ok(json!({"cues":cues,"total":total,"nextOffset":next}))
            }
            TOOL_WATCHED_CONTEXT => {
                let Context { key, radius } = serde_json::from_value(args).map_err(|_| INVALID)?;
                let radius = radius.unwrap_or(2);
                if radius > 6 {
                    return Err(INVALID.into());
                }
                let i = self
                    .lines
                    .iter()
                    .position(|l| l.cue.key == key)
                    .ok_or(INVALID)?;
                let cues = self.quotes(self.neighbors(i, radius));
                Ok(json!({"cues":cues}))
            }
            _ => Err(INVALID.into()),
        }
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Search {
    #[serde(default)]
    query: String,
    season: Option<u32>,
    episode: Option<u32>,
    #[serde(default)]
    offset: usize,
    limit: Option<usize>,
    #[serde(default, rename = "contextLines")]
    context_lines: usize,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Context {
    #[serde(rename = "ref")]
    key: String,
    radius: Option<usize>,
}

pub(crate) fn tool_json(name: &str) -> Option<Value> {
    let (description, schema) = match name {
        TOOL_SEARCH_WATCHED => ("按关键词搜索本轮已看台词（不区分大小写，连续原文），返回命中页与已授权命中总数 total。关键词需要语境时设 contextLines，before 和 after 仅含同集同一连续已看区间的前后句。已知 ref 只缺前后句时用 dawnsight_watched_context。勿省略 query 逐页通读。跨集时可按季或集筛选，nextOffset 为空表示末页。",json!({
            "type":"object","additionalProperties":false,"properties":{
                "query":{"type":"string","maxLength":120},"season":{"type":"integer","minimum":0},
                "episode":{"type":"integer","minimum":0},"offset":{"type":"integer","minimum":0},
                "limit":{"type":"integer","minimum":1,"maximum":24,"default":12},
                "contextLines":{"type":"integer","minimum":0,"maximum":WATCHED_SEARCH_MAX_CONTEXT_LINES,"default":0,"description":"每侧句数。大于 0 时需提供非空关键词。"}
            }
        })),
        TOOL_WATCHED_FRAME => ("按本轮已看台词 ref 查看该句期间的一张画面。按需选 early、middle 或 late，可跨所选剧集补查，本轮最多查询 6 次，失败也计入。图片与原句使用相同 ref。",json!({
            "type":"object","additionalProperties":false,"required":["ref"],"properties":{
                "ref":{"type":"string","minLength":1,"maxLength":128},
                "position":{"type":"string","enum":["early","middle","late"],"default":"middle"}
            }
        })),
        TOOL_WATCHED_CONTEXT => ("按本轮初始或补查的 ref 查看同集同一连续已看区间的前后台词，radius 为每侧句数（0–6），适合补全代词指代、动作结果与对话承接。",json!({
            "type":"object","additionalProperties":false,"required":["ref"],"properties":{
                "ref":{"type":"string"},"radius":{"type":"integer","minimum":0,"maximum":6,"default":2}
            }
        })),
        _ => return None,
    };
    Some(
        json!({"name":name,"description":description,"inputSchema":schema,"annotations":{"readOnlyHint":crate::server::tool_read_only_hint(name)}}),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn watched_search_pages_match_the_full_ordered_selection() {
        let catalog = WatchedCatalog {
            lines: (0..1024)
                .map(|i| Line {
                    span: 1,
                    cue: Quote {
                        key: i.to_string(),
                        quote: if i % 3 == 0 { "Ticket" } else { "Door" }.into(),
                        after_anchor: false,
                        season: Some(1 + i / 512),
                        episode: Some(1 + i / 256 % 2),
                    },
                })
                .collect(),
        };
        let all: Vec<_> = catalog.lines.iter().map(|line| &line.cue).collect();
        let selected: Vec<_> = all
            .iter()
            .copied()
            .filter(|c| c.quote == "Ticket" && c.season == Some(2) && c.episode == Some(2))
            .collect();
        for (mut args, hits) in [
            (json!({}), all),
            (
                json!({"query":" TICKet ", "season":2, "episode":2}),
                selected,
            ),
            (json!({"query":"absent"}), vec![]),
        ] {
            let total = hits.len();
            for offset in [0, 1, 24, total.saturating_sub(1), total, usize::MAX] {
                args["offset"] = json!(offset);
                args["limit"] = json!(24);
                let start = offset.min(total);
                let end = (start + 24).min(total);
                let page = catalog.lookup(TOOL_SEARCH_WATCHED, args.clone()).unwrap();
                assert_eq!(page["cues"], json!(hits[start..end]));
                assert_eq!(page["total"], total);
                assert_eq!(page["nextOffset"], json!((end < total).then_some(end)));
            }
        }
    }
}
