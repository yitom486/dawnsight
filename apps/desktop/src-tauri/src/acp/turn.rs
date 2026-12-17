//! Only live updates for this prompt can change its answer or its usage.
use super::{updates::project_session_update, AcpEvent};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashSet;

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum Accounting {
    TurnCumulative,
    Snapshot,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct TurnSpend {
    accounting: Accounting,
    uncached_input_tokens: u64,
    cached_read_tokens: u64,
    cached_write_tokens: u64,
    output_tokens: u64,
    reasoning_tokens: u64,
    reasoning_included_in_output: bool,
    cost_usd: Option<f64>,
}

/// Sum one final observation per prompt. Context occupancy is never spend.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Spend {
    requests: u64,
    reported: u64,
    snapshots: u64,
    uncached_input_tokens: u64,
    cached_read_tokens: u64,
    cached_write_tokens: u64,
    // Includes reasoning exactly once for every provider.
    output_tokens: u64,
    reasoning_tokens: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    cost_usd: Option<f64>,
}

impl Spend {
    fn read(value: &Value) -> Option<Self> {
        let v: TurnSpend = serde_json::from_value(value.clone()).ok()?;
        let snapshot = matches!(v.accounting, Accounting::Snapshot);
        let output = if v.reasoning_included_in_output {
            if v.reasoning_tokens > v.output_tokens {
                return None;
            }
            v.output_tokens
        } else {
            v.output_tokens.checked_add(v.reasoning_tokens)?
        };
        let total = v
            .uncached_input_tokens
            .checked_add(v.cached_read_tokens)?
            .checked_add(v.cached_write_tokens)?
            .checked_add(output)?;
        if total > (1 << 53) - 1 {
            return None;
        }
        Some(Self {
            requests: 1,
            reported: 1,
            snapshots: u64::from(snapshot),
            uncached_input_tokens: v.uncached_input_tokens,
            cached_read_tokens: v.cached_read_tokens,
            cached_write_tokens: v.cached_write_tokens,
            output_tokens: output,
            reasoning_tokens: v.reasoning_tokens,
            cost_usd: v
                .cost_usd
                .filter(|cost| !snapshot && *cost >= 0.0 && cost.is_finite()),
        })
    }

    pub(super) fn record(&mut self, sample: Option<Self>) {
        self.requests += 1;
        let Some(sample) = sample else {
            self.cost_usd = None;
            return;
        };
        self.cost_usd = if self.requests == 1 {
            sample.cost_usd
        } else {
            self.cost_usd
                .zip(sample.cost_usd)
                .map(|(a, b)| a + b)
                .filter(|x| x.is_finite())
        };
        self.reported += 1;
        self.snapshots += sample.snapshots;
        self.uncached_input_tokens += sample.uncached_input_tokens;
        self.cached_read_tokens += sample.cached_read_tokens;
        self.cached_write_tokens += sample.cached_write_tokens;
        self.output_tokens += sample.output_tokens;
        self.reasoning_tokens += sample.reasoning_tokens;
    }

    pub(super) fn observed(&self) -> Option<Self> {
        (self.reported != 0).then(|| self.clone())
    }
}

#[derive(Default)]
pub(super) struct Reply {
    session: String,
    pub text: String,
    pub spend: Option<Spend>,
    active: Option<String>,
    discarded: HashSet<String>,
    sealed: HashSet<String>,
    committed: usize,
    last_start: usize,
}

impl Reply {
    pub fn new(session: &str) -> Self {
        Self {
            session: session.to_owned(),
            ..Default::default()
        }
    }

    fn seal(&mut self) {
        if let Some(id) = self.active.take() {
            self.sealed.insert(id);
        }
        if self.text.len() > self.committed {
            self.last_start = self.committed;
            self.committed = self.text.len();
        }
    }

    /// Private tasks require a single JSON answer, excluding preceding commentary.
    pub fn answer(mut self) -> String {
        self.seal();
        self.text.split_off(self.last_start).trim_start().to_owned()
    }

    pub fn update(&mut self, params: &Value) -> Vec<AcpEvent> {
        if params["sessionId"].as_str() != Some(self.session.as_str())
            || params["isReplay"] == true
            || params["_meta"]["isReplay"] == true
        {
            return vec![];
        }
        let update = &params["update"];
        let mut events = Vec::new();
        match update["sessionUpdate"].as_str() {
            Some("context_usage") => {
                if let Some(spend) = Spend::read(&update["turnSpend"]) {
                    self.spend = Some(spend.clone());
                    events.push(AcpEvent::TurnSpend { spend });
                }
                return events;
            }
            Some("provider_notice")
                if update["kind"] == "retry"
                    && update["retryAction"] == "reset_pending_message" =>
            {
                if let Some(id) = self.active.take() {
                    self.discarded.insert(id);
                }
                if self.text.len() > self.committed {
                    self.text.truncate(self.committed);
                    events.push(AcpEvent::AgentRevision {
                        text: self.text.clone(),
                    });
                }
            }
            Some("agent_message_item" | "agent_message_chunk") => {
                let item = update["sessionUpdate"] == "agent_message_item";
                let id = update["messageId"].as_str().filter(|id| !id.is_empty());
                if item
                    && (id.is_none()
                        || !matches!(update["phase"].as_str(), Some("started" | "completed")))
                {
                    return events;
                }
                if let Some(id) = id {
                    if item && update["phase"] == "started" {
                        self.discarded.remove(id);
                    }
                    if self.sealed.contains(id) || self.discarded.contains(id) {
                        return events;
                    }
                    if self.active.as_deref() != Some(id) {
                        // Some bridges identify a streamed item only at completion.
                        // Bind anonymous deltas to that completion instead of
                        // treating the complete text as a second answer.
                        if self.active.is_some() || update["phase"] == "started" {
                            self.seal();
                        }
                        self.active = Some(id.to_owned());
                    }
                }
                if item {
                    if update["phase"] == "completed" {
                        if let Some(final_text) = update["text"].as_str().filter(|s| !s.is_empty())
                        {
                            let pending = self.text[self.committed..]
                                .strip_prefix("\n\n")
                                .unwrap_or(&self.text[self.committed..]);
                            if pending != final_text {
                                self.text.truncate(self.committed);
                                if !self.text.is_empty() {
                                    self.text.push_str("\n\n");
                                }
                                self.text.push_str(final_text);
                                events.push(AcpEvent::AgentRevision {
                                    text: self.text.clone(),
                                });
                            }
                        }
                        self.seal();
                    }
                    return events;
                }
                for mut event in project_session_update(params) {
                    if let AcpEvent::AgentMessage { text } = &mut event {
                        if self.committed > 0 && self.committed == self.text.len() {
                            text.insert_str(0, "\n\n");
                        }
                        self.text.push_str(text);
                    }
                    events.push(event);
                }
                return events;
            }
            _ => {}
        }
        events.extend(project_session_update(params));
        events
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn live(update: Value) -> Value {
        json!({"sessionId":"s","update":update})
    }

    fn chunk(id: &str, text: &str) -> Value {
        live(json!({"sessionUpdate":"agent_message_chunk","messageId":id,"content":text}))
    }

    fn done(id: &str, text: &str) -> Value {
        live(
            json!({"sessionUpdate":"agent_message_item","messageId":id,"phase":"completed","text":text}),
        )
    }

    #[test]
    fn retry_only_retracts_pending_and_keeps_final_item_once() {
        let mut stream = Reply::new("s");
        stream.update(&chunk("a", "已查"));
        stream.update(&done("a", "已查询"));
        stream.update(&chunk("b", "废弃"));
        stream.update(&live(
            json!({"sessionUpdate":"provider_notice","kind":"retry"}),
        ));
        assert!(stream.text.ends_with("废弃"));
        let mut retry = live(
            json!({"sessionUpdate":"provider_notice","kind":"retry","retryAction":"reset_pending_message","detail":"secret"}),
        );
        retry["_meta"] = json!({"isReplay":true});
        assert!(stream.update(&retry).is_empty());
        retry["_meta"] = Value::Null;
        let events = stream.update(&retry);
        assert_eq!(
            serde_json::to_value(events).unwrap(),
            json!([{"type":"agentRevision","text":"已查询"},{"type":"providerNotice","kind":"retry"}])
        );
        assert!(stream.update(&done("b", "废弃")).is_empty());
        stream.update(&chunk("c", "{}"));
        stream.update(&done("c", "{}"));
        stream.update(&done("c", "{}"));
        assert_eq!(stream.text, "已查询\n\n{}");
        assert_eq!(stream.answer(), "{}");
    }

    #[test]
    fn anonymous_chunks_accept_a_late_identity_without_duplication() {
        let mut reply = Reply::new("s");
        reply.update(&live(
            json!({"sessionUpdate":"agent_message_chunk","content":"原句"}),
        ));
        assert!(reply.update(&done("a", "原句")).is_empty());
        assert_eq!(reply.text, "原句");
        reply.update(&done("b", "完整回答"));
        assert_eq!(reply.text, "原句\n\n完整回答");
    }

    #[test]
    fn usage_replaces_cumulative_and_distinguishes_snapshots_and_missing_data() {
        let mut stream = Reply::new("s");
        let mut note = live(
            json!({"sessionUpdate":"context_usage","usedTokens":9000,"turnSpend":{
                "uncachedInputTokens":7,"cachedReadTokens":4,"cachedWriteTokens":1,
                "outputTokens":6,"reasoningTokens":2,"reasoningIncludedInOutput":true,
                "costUsd":0.1,"accounting":"turn_cumulative"
            }}),
        );
        note["sessionId"] = json!("elsewhere");
        assert!(stream.update(&note).is_empty());
        note["sessionId"] = json!("s");
        stream.update(&note);
        note["update"]["turnSpend"]["outputTokens"] = json!(9);
        stream.update(&note);
        stream.update(&live(
            json!({"sessionUpdate":"context_usage","usedTokens":30000}),
        ));
        let mut totals = Spend::default();
        totals.record(stream.spend.take());
        assert_eq!(totals.output_tokens, 9);
        assert_eq!(totals.cost_usd, Some(0.1));
        let spend = &mut note["update"]["turnSpend"];
        spend["reasoningIncludedInOutput"] = json!(false);
        spend["accounting"] = json!("snapshot");
        stream.update(&note);
        totals.record(stream.spend.take());
        totals.record(None);
        assert_eq!(
            (totals.requests, totals.reported, totals.snapshots),
            (3, 2, 1)
        );
        assert_eq!(
            (
                totals.output_tokens,
                totals.reasoning_tokens,
                totals.cached_read_tokens
            ),
            (20, 4, 8)
        );
        assert!(totals.cost_usd.is_none());
        note["update"]["turnSpend"]["outputTokens"] = json!(-1);
        assert!(stream.update(&note).is_empty());
    }
}
