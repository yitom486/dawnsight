//! Ephemeral, bounded replay plans. No player lock is held during disk reads.
use crate::{
    mcp::replay::{ReplayPlan, SeriesPlan, WatchMode},
    player::service::replay::Subtitle,
};
use dawnsight_core::media_source::FileRevision;
use std::{
    collections::{HashMap, VecDeque},
    sync::{Arc, Mutex},
};

pub(crate) type Episode = (u32, u32);

pub(crate) struct SeriesScope {
    pub series: String,
    pub current: Episode,
    pub mode: WatchMode,
    pub anchor: u64,
    pub sources: HashMap<Episode, (FileRevision, Subtitle)>,
}

pub(crate) enum WatchedPlan {
    Single(Arc<ReplayPlan>),
    Series(SeriesScope, SeriesPlan),
}

pub(crate) struct WatchedAnswer {
    pub request: String,
    pub id: String,
    pub epoch: u64,
    pub plan: WatchedPlan,
    pub story: Option<crate::commands::story::watched::StoryRecall>,
    pub search: Option<crate::commands::acp::watched::SearchCursor>,
}

#[derive(Default)]
pub struct ReplayCache {
    ordinary: Mutex<VecDeque<(u64, Arc<ReplayPlan>)>>,
    pub(crate) watched: Mutex<Option<Arc<WatchedAnswer>>>,
}

impl ReplayCache {
    pub fn insert(&self, epoch: u64, plan: ReplayPlan) -> Option<()> {
        let mut items = self.ordinary.lock().ok()?;
        // A delayed answer for an older load must not evict a newer plan.
        if items.back().is_some_and(|(current, _)| *current > epoch) {
            return None;
        }
        items.retain(|(old, _)| *old == epoch);
        if items.len() >= 16 {
            items.pop_front();
        }
        items.push_back((epoch, Arc::new(plan)));
        Some(())
    }

    pub fn get(&self, id: &str) -> Option<(u64, Arc<ReplayPlan>)> {
        if let Some(answer) = self.watched.lock().ok()?.as_ref().filter(|a| a.id == id) {
            if let WatchedPlan::Single(plan) = &answer.plan {
                return Some((answer.epoch, plan.clone()));
            }
        }
        self.ordinary
            .lock()
            .ok()?
            .iter()
            .find(|(_, plan)| plan.id() == id)
            .cloned()
    }
}
