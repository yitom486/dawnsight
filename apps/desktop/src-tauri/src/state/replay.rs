//! Ephemeral, bounded replay plans. No player lock is held during disk reads.
use crate::mcp::replay::ReplayPlan;
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

#[derive(Default)]
pub struct ReplayCache(Mutex<VecDeque<(u64, Arc<ReplayPlan>)>>);

impl ReplayCache {
    pub fn insert(&self, epoch: u64, plan: ReplayPlan) -> Option<()> {
        let mut items = self.0.lock().ok()?;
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
        self.0
            .lock()
            .ok()?
            .iter()
            .find(|(_, plan)| plan.id() == id)
            .cloned()
    }
}
