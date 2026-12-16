//! Literal lookup never sends the search terms through the agent path.
//! Alternatives are user input, not claims about character identity.
use super::*;

#[derive(Clone, PartialEq, Eq)]
pub struct WatchedQuery {
    pub(super) question: String,
    alternatives: Vec<String>,
}

impl WatchedQuery {
    pub fn ask(question: &str) -> Self {
        Self {
            question: question.to_owned(),
            alternatives: vec![],
        }
    }

    pub fn local(input: &str) -> Result<Self, Reason> {
        let alternatives = input
            .split(['|', '｜'])
            .map(|s| s.trim().to_lowercase())
            .collect::<Vec<_>>();
        if alternatives.len() > 8
            || alternatives
                .iter()
                .any(|s| s.is_empty() || s.chars().count() > 120)
        {
            return Err(Reason::Malformed);
        }
        Ok(Self {
            question: String::new(),
            alternatives,
        })
    }

    pub fn is_local(&self) -> bool {
        !self.alternatives.is_empty()
    }

    pub(super) fn candidates(
        &self,
        mut cues: Vec<Cue>,
        anchor: u64,
        coverage: &WatchCoverage,
        hints: &DialogueHints<'_>,
    ) -> (Vec<Cue>, Vec<i64>) {
        if !self.is_local() {
            return rank::ranked(cues, &self.question, anchor, coverage, hints);
        }
        // No tokenization, inferred synonyms, context padding or query language.
        // Preserve the original dialogue for the subsequent proof check.
        let mut seen = HashSet::new();
        cues.retain(|cue| {
            let text = cue.text.to_lowercase();
            self.alternatives.iter().any(|phrase| text.contains(phrase))
                && seen.insert((cue.start_ms, cue.end_ms))
        });
        cues.sort_by_key(|c| c.end_ms.abs_diff(anchor));
        cues.truncate(MAX_SELECTION);
        (cues, vec![])
    }
}
