//! Page one continuous round-robin stream. Restarting allocation at each
//! page boundary would favor the earliest episodes when six is not divisible
//! by the number of tracks. Only the selected six cues acquire replay IDs.
use super::*;

impl WatchedOffer {
    pub fn local_count(&self) -> usize {
        self.local.len()
    }

    pub fn local_page(
        mut self,
        active: &MediaSource,
        page: usize,
    ) -> Result<Option<(ReplayPreview, ReplayPlan)>, Reason> {
        bind(std::iter::once(&mut self), page)?;
        let refs = self.chronological().into_iter().cloned().collect();
        self.select_refs(active, refs)
    }
}

pub(super) fn bind<'a>(
    parts: impl Iterator<Item = &'a mut WatchedOffer>,
    page: usize,
) -> Result<(), Reason> {
    let parts = parts.collect::<Vec<_>>();
    if parts.iter().any(|p| !p.query.is_local()) {
        return Err(Reason::Unauthorized);
    }
    let total = parts.iter().map(|p| p.local_count()).sum::<usize>();
    let offset = page
        .checked_mul(LOCAL_PAGE_SIZE)
        .ok_or(Reason::InvalidRange)?;
    if page > 0 && offset >= total {
        return Err(Reason::InvalidRange);
    }
    let mut windows = vec![(0usize, 0usize); parts.len()];
    let mut index = 0;
    let end = total.min(offset.saturating_add(LOCAL_PAGE_SIZE));
    while index < end {
        for (part, (skip, take)) in parts.iter().zip(&mut windows) {
            if index == end {
                break;
            }
            if *skip + *take == part.local_count() {
                continue;
            }
            if index < offset {
                *skip += 1;
            } else {
                *take += 1;
            }
            index += 1;
        }
    }
    for (part, (skip, take)) in parts.into_iter().zip(windows) {
        let lines = std::mem::take(&mut part.local)
            .into_iter()
            .skip(skip)
            .take(take);
        part.refs = register_lines(&mut part.turn, lines);
    }
    Ok(())
}
