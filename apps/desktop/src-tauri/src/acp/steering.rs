use std::sync::{
    atomic::{AtomicU64, Ordering},
    Mutex, MutexGuard,
};

use serde_json::Value;

/// Only the opened handle can confirm in-turn injection. A queue starts a later turn.
pub(super) fn allows_injection(opened: &Value) -> bool {
    opened.pointer("/controls/steering").and_then(Value::as_str) == Some("inject")
}

#[derive(Default)]
pub(super) struct SteeringGate {
    active: Mutex<Option<SteeringTurn>>,
}

pub(super) struct SteeringTurn {
    pub session_id: String,
    pub engine_gen: u64,
    pub token: String,
}

impl SteeringGate {
    pub fn begin(&self, session_id: String, engine_gen: u64) -> Option<SteeringLease<'_>> {
        let mut active = self.active.lock().ok()?;
        if active.is_some() {
            return None;
        }
        // Multiple live profiles can each have a first turn. Never reuse a token.
        static NEXT_TURN: AtomicU64 = AtomicU64::new(1);
        let token = NEXT_TURN
            .fetch_add(1, Ordering::Relaxed)
            .wrapping_add(1)
            .to_string();
        *active = Some(SteeringTurn {
            session_id,
            engine_gen,
            token: token.clone(),
        });
        Some(SteeringLease { gate: self, token })
    }

    pub fn active_for(&self, token: &str) -> Option<MutexGuard<'_, Option<SteeringTurn>>> {
        let active = self.active.lock().ok()?;
        active
            .as_ref()
            .is_some_and(|turn| turn.token == token)
            .then_some(active)
    }
}

pub(super) struct SteeringLease<'a> {
    gate: &'a SteeringGate,
    pub token: String,
}

impl Drop for SteeringLease<'_> {
    fn drop(&mut self) {
        if let Ok(mut turn) = self.gate.active.lock() {
            *turn = None;
        }
    }
}

pub(super) fn confirms_live_turn(note: &Value, session_id: &str) -> bool {
    note.get("notification").and_then(Value::as_str) == Some("session/update")
        && note.pointer("/params/sessionId").and_then(Value::as_str) == Some(session_id)
        && note.pointer("/params/isReplay").and_then(Value::as_bool) != Some(true)
        && note
            .pointer("/params/_meta/isReplay")
            .and_then(Value::as_bool)
            != Some(true)
        && matches!(
            note.pointer("/params/update/sessionUpdate")
                .and_then(Value::as_str),
            Some(
                "agent_message_chunk"
                    | "agent_thought_chunk"
                    | "tool_call"
                    | "tool_call_update"
                    | "plan"
            )
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_explicit_session_injection_enables_steering() {
        assert!(allows_injection(&json!({"controls":{"steering":"inject"}})));
        for opened in [
            json!({}),
            json!({"capabilities":{"steering":"inject"}}),
            json!({"controls":{"steering":"queue"}}),
            json!({"controls":{"steering":true}}),
            json!({"controls":{"steering":"unknown"}}),
        ] {
            assert!(!allows_injection(&opened));
        }
    }

    #[test]
    fn gate_rejects_unstarted_and_stale_turns() {
        let gate = SteeringGate::default();
        assert!(gate.active_for("1").is_none());
        let first = gate.begin("session".into(), 7).unwrap();
        assert_eq!(
            gate.active_for(&first.token)
                .unwrap()
                .as_ref()
                .unwrap()
                .engine_gen,
            7
        );
        assert!(gate.begin("other".into(), 7).is_none());
        let stale = first.token.clone();
        drop(first);
        assert!(gate.active_for(&stale).is_none());
        let next = gate.begin("session".into(), 7).unwrap();
        assert_ne!(next.token, stale);
        assert!(gate.active_for(&stale).is_none());
    }

    #[test]
    fn unrelated_or_replayed_updates_cannot_enable_steering() {
        let mut note = json!({
            "notification": "session/update",
            "params": {
                "sessionId": "expected",
                "update": { "sessionUpdate": "agent_message_chunk" }
            }
        });
        assert!(confirms_live_turn(&note, "expected"));
        assert!(!confirms_live_turn(&note, "different"));
        note["params"]["isReplay"] = json!(true);
        assert!(!confirms_live_turn(&note, "expected"));
        note["params"]["isReplay"] = json!(false);
        note["params"]["update"]["sessionUpdate"] = json!("available_commands_update");
        assert!(!confirms_live_turn(&note, "expected"));
    }
}
