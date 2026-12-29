//! The desktop resolves episode identities. Each episode keeps its own
//! transcript, watch proof and clock, even when two quotes are identical.
use super::*;

type Episode = (u32, u32);
type Range = (Episode, u64, u64);

pub struct SeriesOffer {
    current: Episode,
    parts: Vec<(Episode, WatchedOffer)>,
}

pub struct SeriesPlan {
    parts: Vec<(Episode, MediaSource, ReplayPlan)>,
    order: Vec<(usize, usize)>,
}

impl SeriesOffer {
    pub fn new(current: Episode, mut parts: Vec<(Episode, WatchedOffer)>) -> Result<Self, Reason> {
        if !(2..=4).contains(&parts.len()) || !parts.iter().any(|(ep, _)| *ep == current) {
            return Err(Reason::Unauthorized);
        }
        parts.sort_by_key(|(ep, _)| *ep);
        let mode = parts[0]
            .1
            .turn
            .watched
            .as_ref()
            .ok_or(Reason::Unauthorized)?
            .0;
        let query = parts[0].1.query.clone();
        let mut seen = HashSet::new();
        let mut files = HashSet::new();
        // Share the budget fairly, redistributing unused slots from short episodes.
        let mut left = if query.is_local() {
            0 // Local quotas are computed across the full result set in local_page.
        } else {
            rank::MAX_CUES
        };
        let mut chars = rank::MAX_QUOTE_CHARS;
        let mut sizes = vec![0; parts.len()];
        while left > 0 {
            let before = left;
            for (i, (_, offer)) in parts.iter().enumerate() {
                if left == 0 {
                    break;
                }
                let Some(key) = offer.refs.get(sizes[i]) else {
                    continue;
                };
                let quote = offer.turn.entries[key]
                    .citation
                    .quote
                    .as_deref()
                    .ok_or(Reason::Unavailable)?;
                let length = quote.chars().count();
                if length <= chars {
                    chars -= length;
                    sizes[i] += 1;
                    left -= 1;
                }
            }
            if before == left {
                break;
            }
        }
        for ((ep, offer), limit) in parts.iter_mut().zip(sizes) {
            let turn = &mut offer.turn;
            let anchor = turn.snapshot.anchor.as_ref().ok_or(Reason::Unauthorized)?;
            if offer.query != query
                || anchor.season.zip(anchor.episode) != Some(*ep)
                || !seen.insert(*ep)
                || !files.insert(turn.revision.canonical.clone())
                || turn.watched.as_ref().map(|v| v.0) != Some(mode)
                || (mode == WatchMode::Strict && *ep > current)
                || (*ep != current && !offer.has_visible)
            {
                return Err(Reason::Unauthorized);
            }
            offer.refs.truncate(limit);
            turn.entries.retain(|key, _| offer.refs.contains(key));
        }
        Ok(Self { current, parts })
    }

    pub fn hint_ids(&self) -> impl Iterator<Item = HintRef> + '_ {
        self.parts.iter().flat_map(|(_, part)| part.hint_ids())
    }

    pub fn catalog(&mut self) -> Result<WatchedCatalog, Reason> {
        let mut catalog = WatchedCatalog::default();
        for (ep, part) in &mut self.parts {
            catalog.append(part, Some((*ep, self.current)))?;
        }
        Ok(catalog)
    }

    pub fn prompt(&self) -> String {
        self.question_prompt(false)
    }

    pub fn question_prompt(&self, frames: bool) -> String {
        let question = &self.parts[0].1.query.question;
        let mut cues = Vec::new();
        for (ep, offer) in &self.parts {
            for key in offer.chronological() {
                let c = &offer.turn.entries[key].citation;
                let after = *ep > self.current
                    || (*ep == self.current && offer.turn.cue_after_focus(c.end_ms));
                cues.push(json!([key, ep.0, ep.1, after, c.quote]));
            }
        }
        let input = json!({
            "question": question,
            "current": self.current,
            "columns": ["ref", "season", "episode", "afterAnchor", "quote"],
            "cues": cues
        });
        response::prompt(input, frames)
    }

    pub fn select(self, response: &str) -> Result<Option<(WatchedPreview, SeriesPlan)>, Reason> {
        if self.parts[0].1.query.is_local() {
            return Err(Reason::Unauthorized);
        }
        response::bind(response, |refs| self.select_refs(refs))
    }

    pub fn local_count(&self) -> usize {
        self.parts.iter().map(|(_, part)| part.local_count()).sum()
    }

    pub fn local_page(
        mut self,
        page: usize,
    ) -> Result<Option<(ReplayPreview, SeriesPlan)>, Reason> {
        pages::bind(self.parts.iter_mut().map(|(_, part)| part), page)?;
        let refs = self
            .parts
            .iter()
            .flat_map(|(_, offer)| offer.chronological())
            .cloned()
            .collect();
        self.select_refs(refs)
    }

    fn select_refs(self, refs: Vec<String>) -> Result<Option<(ReplayPreview, SeriesPlan)>, Reason> {
        if refs.is_empty() {
            return Ok(None);
        }
        let mut groups = vec![Vec::new(); self.parts.len()];
        let mut order = Vec::new();
        for key in refs {
            let i = self
                .parts
                .iter()
                .position(|(_, offer)| offer.refs.contains(&key) || offer.extra.contains_key(&key))
                .ok_or(Reason::Unauthorized)?;
            order.push((i, groups[i].len()));
            groups[i].push(key);
        }
        let mut preview = ReplayPreview {
            id: format!("series-{}", self.parts[0].1.turn.media_id),
            segments: vec![],
            total_ms: 0,
            omissions: vec![],
        };
        let mut parts = Vec::new();
        let mut segments = Vec::new();
        let mut slots = Vec::new();
        for ((ep, offer), keys) in self.parts.into_iter().zip(groups) {
            slots.push(parts.len());
            if keys.is_empty() {
                continue;
            }
            let path = offer
                .turn
                .snapshot
                .anchor
                .as_ref()
                .ok_or(Reason::Unauthorized)?
                .media_path
                .clone();
            let media = MediaSource::Local { path };
            let (mut part, plan) = offer
                .select_refs(&media, keys)?
                .ok_or(Reason::Unavailable)?;
            for segment in &mut part.segments {
                segment.episode = Some(ep);
            }
            preview.total_ms = preview
                .total_ms
                .checked_add(part.total_ms)
                .ok_or(Reason::InvalidRange)?;
            segments.push(part.segments);
            parts.push((ep, media, plan));
        }
        for (i, j) in &mut order {
            *i = slots[*i];
            preview
                .segments
                .push(segments[*i].get(*j).ok_or(Reason::Unavailable)?.clone());
        }
        Ok(Some((preview, SeriesPlan { parts, order })))
    }
}

impl SeriesPlan {
    pub fn recheck(&self, index: Option<usize>) -> Result<Vec<Range>, Reason> {
        let order = match index {
            Some(i) => std::slice::from_ref(self.order.get(i).ok_or(Reason::InvalidRange)?),
            None => &self.order[..],
        };
        let ranges = self
            .parts
            .iter()
            .map(|(_, media, plan)| plan.recheck(media, None))
            .collect::<Result<Vec<_>, _>>()?;
        order
            .iter()
            .map(|&(i, j)| {
                let &(start, end) = ranges[i].get(j).ok_or(Reason::Unavailable)?;
                Ok((self.parts[i].0, start, end))
            })
            .collect()
    }
}

impl SeriesOffer {
    pub fn frame(
        &mut self,
        request: &FrameRequest,
        live: impl Fn(&FileRevision, u64, u64) -> bool,
        cancelled: impl Fn() -> bool,
    ) -> Option<Vec<u8>> {
        let (_, part) = self.parts.iter_mut().find(|(_, part)| {
            part.refs.contains(&request.key) || part.extra.contains_key(&request.key)
        })?;
        part.frame(request, live, cancelled)
    }
}
