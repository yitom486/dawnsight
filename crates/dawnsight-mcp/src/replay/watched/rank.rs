//! Per-question lexical retrieval. Only cues already cleared by ReplayTurn
//! participate in term frequencies, context expansion or time ranking.
use super::*;
use std::cmp::Reverse;

pub(super) const MAX_CUES: usize = 96;
pub(super) const MAX_QUOTE_CHARS: usize = 12_000;
const CONTEXT_GAP_MS: u64 = 8_000;

// Use overlapping groups for unsegmented text, so e.g. 小林藏起车票
// matches both 小林 and 车票 without consulting a character database.
fn unsegmented(c: char) -> bool {
    matches!(c as u32, 0x3040..=0x30ff | 0x3400..=0x9fff | 0xf900..=0xfaff | 0x20000..=0x323af)
}

fn terms(text: &str, min_gram: usize, mut emit: impl FnMut(&str)) {
    let normalized = text.to_lowercase();
    for mut word in normalized.split(|c: char| !c.is_alphanumeric()) {
        while let Some(first) = word.chars().next() {
            let cjk = unsegmented(first);
            let end = word.find(|c| unsegmented(c) != cjk).unwrap_or(word.len());
            let run = &word[..end];
            word = &word[end..];
            if !cjk || run.len() == first.len_utf8() {
                emit(run);
                continue;
            }
            let boundaries = run
                .char_indices()
                .map(|(i, _)| i)
                .chain([run.len()])
                .collect::<Vec<_>>();
            for n in min_gram..=3 {
                for span in boundaries.windows(n + 1) {
                    emit(&run[span[0]..span[n]]);
                }
            }
        }
    }
}

// Count a term only once per cue. Rare matches distinguish a name or a
// specific object from words repeated throughout a long transcript.
fn hits(cues: &[Cue], question: &str, anchor: u64) -> Vec<usize> {
    let mut query = HashMap::new();
    terms(question, 2, |term| {
        let id = query.len();
        query.entry(term.to_owned()).or_insert(id);
    });
    if query.is_empty() {
        return vec![];
    }
    // Match a single character inside a longer line only if the question
    // explicitly separated it, for example 谁提到过「雷」.
    let min_gram = if query
        .keys()
        .any(|term| term.chars().count() == 1 && term.starts_with(unsegmented))
    {
        1
    } else {
        2
    };
    let mut counts = vec![0usize; query.len()];
    let mut matches = Vec::new();
    let mut ids = Vec::new();
    for (i, cue) in cues.iter().enumerate() {
        terms(&cue.text, min_gram, |term| {
            if let Some(id) = query.get(term) {
                ids.push(*id)
            }
        });
        if ids.is_empty() {
            continue;
        }
        ids.sort_unstable();
        ids.dedup();
        for &id in &ids {
            counts[id] += 1;
        }
        matches.push((i, std::mem::take(&mut ids)));
    }
    let weights = counts
        .into_iter()
        .map(|n| 1 + ((cues.len() + 1) / (n + 1)).ilog2())
        .collect::<Vec<_>>();
    matches.sort_by_cached_key(|(i, terms)| {
        let score = terms.iter().map(|&id| weights[id]).sum::<u32>();
        (Reverse(score), cues[*i].end_ms.abs_diff(anchor))
    });
    matches.into_iter().map(|(i, _)| i).collect()
}

// Exact phrases are stronger than the same words in a different order.
// Limit the scan to four user-supplied phrases on the authorized live track.
fn quoted_hits(cues: &[Cue], question: &str, near: &[usize]) -> Vec<usize> {
    let mut phrases = Vec::new();
    let mut chars = question.char_indices();
    while let Some((start, open)) = chars.next() {
        let close = match open {
            '「' => '」',
            '“' => '”',
            '"' => '"',
            _ => continue,
        };
        let Some((end, _)) = chars.find(|&(_, c)| c == close) else {
            break;
        };
        let phrase = question[start + open.len_utf8()..end].trim().to_lowercase();
        if (2..=120).contains(&phrase.chars().count()) && !phrases.contains(&phrase) {
            phrases.push(phrase);
            if phrases.len() == 4 {
                break;
            }
        }
    }
    if phrases.is_empty() {
        return vec![];
    }
    let mut found = vec![Vec::new(); phrases.len()];
    for &i in near {
        let line = cues[i].text.to_lowercase();
        for (phrase, indices) in phrases.iter().zip(&mut found) {
            if indices.len() < 2 && line.contains(phrase) {
                indices.push(i);
            }
        }
        if found.iter().all(|indices| indices.len() == 2) {
            break;
        }
    }
    // Give each phrase a turn before admitting repeats.
    let mut result = Vec::new();
    for n in 0..2 {
        result.extend(found.iter().filter_map(|indices| indices.get(n).copied()));
    }
    result
}

// Small, auditable query expansions. Never expand names, pronouns or
// character relationships. No inferred terms enter the prompt or proof.
const RELATED: &[&[&str]] = &[
    &["被骗", "受骗", "上当", "中了圈套", "被蒙在鼓里"],
    &["辞职", "离职", "辞去职务", "递交辞呈"],
    &["去世", "过世", "病逝", "逝世", "离开人世"],
    &["保密", "守口如瓶", "别说出去", "不要外传"],
    &["道歉", "赔礼", "对不起", "致歉"],
    &["失踪", "下落不明", "不知所踪", "音讯全无"],
    &["承认错误", "认错", "承认过错"],
    &["撒谎", "说谎", "撒了谎", "说了谎"],
    &["辞退", "解雇", "开除", "炒鱿鱼"],
    &["报警", "报案", "叫警察"],
    &["结婚", "成婚", "举行婚礼"],
];

fn expanded_hits(cues: &[Cue], question: &str, near: &[usize]) -> Vec<usize> {
    let alternatives = RELATED
        .iter()
        .filter(|group| group.iter().any(|word| question.contains(word)))
        .flat_map(|group| group.iter().copied())
        .filter(|word| !question.contains(word))
        .collect::<Vec<_>>();
    if alternatives.is_empty() {
        return Vec::new();
    }
    near.iter()
        .copied()
        .filter(|&i| alternatives.iter().any(|word| cues[i].text.contains(word)))
        .take(8)
        .collect()
}

// Keep the strongest direct hit and interleave supplemental results.
// A hit that already ranks higher never needs an additional proof.
fn promote(hits: &mut Vec<usize>, i: usize, n: usize) -> bool {
    let slot = (1 + n * 5).min(hits.len());
    if let Some(old) = hits.iter().position(|&j| j == i) {
        if old <= slot {
            return false;
        }
        hits.remove(old);
    }
    hits.insert(slot, i);
    true
}

fn mentions_term(haystack_lower: &str, needle_lower: &str) -> bool {
    if needle_lower.chars().count() < 2 {
        return false;
    }
    let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    haystack_lower.match_indices(needle_lower).any(|(i, _)| {
        !(needle_lower.starts_with(word) && haystack_lower[..i].ends_with(word)
            || needle_lower.ends_with(word)
                && haystack_lower[i + needle_lower.len()..].starts_with(word))
    })
}

fn alias_hits(
    cues: &[Cue],
    question: &str,
    anchor: u64,
    aliases: &[AliasHint<'_>],
) -> Vec<(usize, i64)> {
    if aliases.is_empty() {
        return Vec::new();
    }
    let normalized: Vec<(i64, String)> = aliases
        .iter()
        .map(|a| (a.id, a.term.trim().to_lowercase()))
        .filter(|(_, term)| term.chars().count() >= 2)
        .collect();
    if normalized.is_empty() {
        return Vec::new();
    }
    let mut query_terms = HashSet::new();
    terms(question, 2, |term| {
        query_terms.insert(term.to_owned());
    });
    let mut matched: Vec<(usize, i64, usize)> = Vec::new();
    for (i, cue) in cues.iter().enumerate() {
        let lower = cue.text.to_lowercase();
        let Some(&(alias_id, _)) = normalized
            .iter()
            .find(|(_, term)| mentions_term(&lower, term))
        else {
            continue;
        };
        let mut overlap = HashSet::new();
        if !query_terms.is_empty() {
            terms(&cue.text, 2, |term| {
                if query_terms.contains(term) {
                    overlap.insert(term.to_owned());
                }
            });
        }
        matched.push((i, alias_id, overlap.len()));
    }
    matched.sort_by_key(|&(i, _, overlap)| (Reverse(overlap), cues[i].end_ms.abs_diff(anchor)));
    matched
        .into_iter()
        .take(6)
        .map(|(i, id, _)| (i, id))
        .collect()
}

fn nearby(line: &Cue, other: &Cue, coverage: &WatchCoverage) -> bool {
    let gap = line
        .start_ms
        .max(other.start_ms)
        .saturating_sub(line.end_ms.min(other.end_ms));
    gap <= CONTEXT_GAP_MS
        && coverage.covers(
            line.start_ms.min(other.start_ms),
            line.end_ms.max(other.end_ms),
        )
}

// A pronoun can recur after an intervening exchange. Offer the original
// line as context, never infer a speaker or a character's identity.
fn leading_pronoun(text: &str) -> Option<&'static str> {
    let text = text.trim_start_matches(|c: char| !c.is_alphanumeric());
    ["他们", "她们", "它们", "他", "她", "它"]
        .into_iter()
        .find(|word| text.starts_with(word))
}

pub(super) fn ranked(
    mut cues: Vec<Cue>,
    question: &str,
    anchor: u64,
    coverage: &WatchCoverage,
    hints: &DialogueHints<'_>,
) -> (Vec<Cue>, Vec<HintRef>) {
    cues.sort_by_key(|c| c.start_ms);
    let mut near = (0..cues.len()).collect::<Vec<_>>();
    near.sort_by_key(|&i| cues[i].end_ms.abs_diff(anchor));
    let mut hits = hits(&cues, question, anchor);
    // Base this small expansion on literal matches only. Archive hints and
    // related terms below must not create additional pronoun matches.
    let mut follow_ups = Vec::new();
    if let Some(pronoun) = leading_pronoun(question) {
        for &i in hits.iter().take(4) {
            if let Some(j) = (i + 2..cues.len().min(i + 4)).find(|&j| {
                leading_pronoun(&cues[j].text) == Some(pronoun)
                    && nearby(&cues[i], &cues[j], coverage)
            }) {
                follow_ups.push(j);
            }
        }
    }
    let expanded = expanded_hits(&cues, question, &near);
    // Keep the top literal hit first. At most one related expression per
    // four direct hits, with room for an expansion even on a busy track.
    for (n, i) in expanded.into_iter().enumerate() {
        promote(&mut hits, i, n);
    }
    for (n, i) in quoted_hits(&cues, question, &near).into_iter().enumerate() {
        promote(&mut hits, i, n);
    }
    let mut hint_ids = Vec::new();
    let mut promoted_aliases = 0;
    for (i, alias_id) in alias_hits(&cues, question, anchor, &hints.aliases) {
        if promote(&mut hits, i, promoted_aliases) {
            promoted_aliases += 1;
            let token = HintRef::Alias(alias_id);
            if !hint_ids.contains(&token) {
                hint_ids.push(token);
            }
        }
    }
    // A mark or verified claim can prioritize an existing line, never supply
    // a new quote. Keep the strongest literal hit first, then interleave up to
    // four cues, nearest first. Only these dependencies need revalidation.
    let mut promoted_cues = 0;
    if !hints.cues.is_empty() {
        for &i in &near {
            let cue = &cues[i];
            let Some(&id) = hints
                .cues
                .get(&(cue.start_ms, cue.end_ms, cue.text.as_str()))
            else {
                continue;
            };
            if promote(&mut hits, i, promoted_cues) {
                promoted_cues += 1;
                if !hint_ids.contains(&id) {
                    hint_ids.push(id);
                }
                if promoted_cues == 4 {
                    break;
                }
            }
        }
    }
    let mut context = Vec::new();
    for &i in &hits {
        for j in [i.checked_sub(1), Some(i + 1)].into_iter().flatten() {
            let Some(other) = cues.get(j) else { continue };
            if nearby(&cues[i], other, coverage) {
                context.push(j);
            }
        }
    }
    context.extend(follow_ups);
    // Every prefix also works as a smaller episode quota. Give two slots
    // to direct hits, one to context and one to the playhead per round.
    let mut streams = [hits.into_iter(), context.into_iter(), near.into_iter()];
    let mut picked = vec![false; cues.len()];
    let mut out = Vec::new();
    let mut remaining = MAX_QUOTE_CHARS;
    while out.len() < MAX_CUES {
        let before = out.len();
        for stream in [0, 0, 1, 2] {
            if out.len() == MAX_CUES {
                break;
            }
            if let Some(i) = streams[stream].find(|&i| !picked[i]) {
                let size = cues[i].text.chars().count();
                if size > remaining {
                    return (out, hint_ids);
                }
                remaining -= size;
                picked[i] = true;
                out.push(cues[i].clone());
            }
        }
        if before == out.len() {
            break;
        }
    }
    (out, hint_ids)
}
