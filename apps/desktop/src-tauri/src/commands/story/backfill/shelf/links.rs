//! Optional expansion. Archive labels guide retrieval but can never supply
//! dialogue, time ranges, track identity or playback authorization.
use super::*;
use dawnsight_library::{SubtitleCitation, SubtitleLinks};
use std::collections::{BTreeMap, HashMap};

#[derive(Clone, Serialize, PartialEq, Eq, Debug)]
pub(super) struct Title {
    title: String,
    confirmed: bool,
    matched: bool,
}

#[derive(Default)]
pub(super) struct Links {
    equivalents: HashMap<String, Vec<String>>,
    citations: HashMap<String, BTreeMap<usize, Vec<Title>>>,
}

fn locate(cues: &[SubtitleCueInput], proof: &SubtitleCitation) -> Option<usize> {
    let start = cues.partition_point(|c| c.start_ms < proof.start_ms);
    cues[start..]
        .iter()
        .take_while(|c| c.start_ms == proof.start_ms)
        .position(|c| c.end_ms == proof.end_ms && c.text == proof.quote)
        .map(|i| i + start)
}

impl Links {
    pub fn build(
        records: &SubtitleLinks,
        words: &[String],
        sources: &[(&SavedSubtitle, Source)],
        load: impl Fn(&SavedSubtitle, &str) -> Result<std::sync::Arc<index::Prepared>>,
    ) -> Result<Self> {
        let mut tracks: BTreeMap<Episode, Vec<_>> = BTreeMap::new();
        for (asset, s) in sources {
            tracks
                .entry((s.season, s.episode))
                .or_default()
                .push((*asset, &s.token));
        }
        let mut owners: BTreeMap<String, BTreeSet<i64>> = BTreeMap::new();
        for name in &records.names {
            if tracks.contains_key(&name.first) && tracks.contains_key(&name.revealed) {
                owners
                    .entry(normalize(&name.name))
                    .or_default()
                    .insert(name.owner);
            }
        }
        let mut links = Self::default();
        for word in words {
            let Some(ids) = owners
                .get(word)
                .filter(|ids| ids.len() == 1 && word.chars().count() > 1)
            else {
                continue;
            };
            let aliases: Vec<_> = owners
                .iter()
                .filter(|(name, group)| *group == ids && *name != word && name.chars().count() > 1)
                .map(|(name, _)| name.clone())
                .collect();
            if !aliases.is_empty() {
                links.equivalents.insert(word.clone(), aliases);
            }
        }

        // All evidence for one episode must coexist on a single valid track.
        // Don't splice two editions together to complete an incomplete proof.
        let mut by_episode: BTreeMap<Episode, BTreeMap<usize, Vec<&SubtitleCitation>>> =
            BTreeMap::new();
        for (id, claim) in records.titles.iter().enumerate() {
            if !tracks.contains_key(&claim.revealed)
                || claim
                    .lines
                    .iter()
                    .any(|line| !tracks.contains_key(&line.episode))
            {
                continue;
            }
            for line in &claim.lines {
                by_episode
                    .entry(line.episode)
                    .or_default()
                    .entry(id)
                    .or_default()
                    .push(line);
            }
        }
        // Read each referenced version once, even for series too large to cache.
        let mut verified: BTreeMap<usize, Vec<(&str, usize)>> = BTreeMap::new();
        let mut incomplete = BTreeSet::new();
        for (ep, required) in by_episode {
            let mut pending: BTreeSet<_> = required.keys().copied().collect();
            for (asset, token) in tracks.get(&ep).into_iter().flatten() {
                let prepared = load(asset, token)?;
                for (&id, proofs) in &required {
                    if let Some(indices) = proofs
                        .iter()
                        .map(|line| locate(&prepared.cues, line))
                        .collect::<Option<Vec<_>>>()
                    {
                        pending.remove(&id);
                        verified
                            .entry(id)
                            .or_default()
                            .extend(indices.into_iter().map(|i| (token.as_str(), i)));
                    }
                }
            }
            incomplete.extend(pending);
        }
        for (id, locations) in verified {
            if !incomplete.contains(&id) {
                let claim = &records.titles[id];
                let label = normalize(&claim.title);
                let title = Title {
                    title: claim.title.clone(),
                    confirmed: claim.confirmed,
                    matched: !words.is_empty() && words.iter().all(|w| label.contains(w)),
                };
                for (token, i) in locations {
                    let labels = links
                        .citations
                        .entry(token.to_owned())
                        .or_default()
                        .entry(i)
                        .or_default();
                    if !labels.contains(&title) {
                        labels.push(title.clone());
                    }
                }
            }
        }
        Ok(links)
    }

    pub fn aliases(&self, words: &[String], text: &str) -> Vec<String> {
        words
            .iter()
            .filter(|word| !text.contains(*word))
            .map(|word| {
                self.equivalents
                    .get(word)?
                    .iter()
                    .find(|alias| text.contains(*alias))
                    .map(|alias| format!("{word} → {alias}"))
            })
            .collect::<Option<Vec<_>>>()
            .unwrap_or_default()
    }

    pub fn labels(&self, token: &str, i: usize, span: usize) -> Vec<Title> {
        let mut labels = vec![];
        if let Some(index) = self.citations.get(token) {
            for (_, set) in index.range(i..i + span) {
                for title in set {
                    if !labels.contains(title) {
                        labels.push(title.clone());
                    }
                }
            }
        }
        labels
    }

    pub fn find(
        &self,
        prepared: &index::Prepared,
        token: &str,
        words: &[String],
        mut emit: impl FnMut(usize, usize),
    ) {
        let literal = |text: &str| words.iter().all(|word| text.contains(word));
        let titles = self.citations.get(token);
        if words.is_empty() || (self.equivalents.is_empty() && titles.is_none()) {
            prepared.find(literal, emit);
            return;
        }
        // Always keep the original search's adjacent pairs, even if a single
        // cue is also a match by alias or title.
        let mut hits = BTreeSet::new();
        prepared.find(literal, |i, n| {
            hits.insert((i, n));
        });
        if !self.equivalents.is_empty() {
            prepared.find(
                |text| {
                    words.iter().all(|word| {
                        text.contains(word)
                            || self.equivalents.get(word).is_some_and(|aliases| {
                                aliases.iter().any(|name| text.contains(name))
                            })
                    })
                },
                |i, n| {
                    hits.insert((i, n));
                },
            );
        }
        if let Some(titles) = titles {
            for (&i, labels) in titles {
                if labels.iter().any(|label| label.matched) {
                    hits.insert((i, 1));
                }
            }
        }
        for (i, n) in hits {
            emit(i, n);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dawnsight_library::{SubtitleName, SubtitleTitle};
    use std::sync::Arc;
    fn asset(ep: u32) -> SavedSubtitle {
        SavedSubtitle {
            season: 1,
            episode: ep,
            hash: String::new(),
            version: String::new(),
            choice: String::new(),
            lines: 2,
            analyzed: true,
        }
    }
    fn src(ep: u32, token: &str) -> Source {
        Source {
            season: 1,
            episode: ep,
            label: String::new(),
            token: token.into(),
            analyzed: true,
            lines: 2,
            matches: None,
        }
    }
    fn data(texts: [&str; 2]) -> Arc<index::Prepared> {
        Arc::new(index::Prepared::new(
            texts
                .into_iter()
                .enumerate()
                .map(|(i, text)| SubtitleCueInput {
                    cue_index: i as u32,
                    start_ms: i as u64 * 1000,
                    end_ms: i as u64 * 1000 + 900,
                    text: text.into(),
                })
                .collect(),
        ))
    }
    #[test]
    fn backfill_aliases_require_visible_unique_owners_and_preserve_literal_pairs() {
        let name = |owner, name: &str, ep| SubtitleName {
            owner,
            name: name.into(),
            first: (1, 1),
            revealed: (1, ep),
        };
        let mut records = SubtitleLinks {
            names: vec![
                name(1, "周禾", 1),
                name(1, "阿禾", 1),
                name(1, "小周", 1),
                name(2, "小周", 1),
                name(1, "队长", 2),
            ],
            titles: vec![],
        };
        let file = asset(1);
        let sources = [(&file, src(1, "a"))];
        let words = terms("周禾 钥匙").unwrap();
        let prepared = data(["周禾", "阿禾把钥匙藏了"]);
        let find = |records: &SubtitleLinks| {
            let links = Links::build(records, &words, &sources, |_, _| unreachable!()).unwrap();
            let mut hits = vec![];
            links.find(&prepared, "a", &words, |i, n| hits.push((i, n)));
            (hits, links)
        };
        let (hits, links) = find(&records);
        assert_eq!(hits, [(0, 2), (1, 1)]);
        assert_eq!(links.aliases(&words, "阿禾把钥匙藏了"), ["周禾 → 阿禾"]);
        assert!(links.aliases(&words, "队长拿钥匙").is_empty());
        assert!(links.aliases(&words, "小周拿钥匙").is_empty());
        records.names.push(name(2, "阿禾", 1));
        assert_eq!(find(&records).0, [(0, 2)]);
    }
    #[test]
    fn backfill_titles_require_complete_exact_citations_per_track_and_across_episodes() {
        let proof = |episode, i: u64, text: &str| SubtitleCitation {
            episode: (1, episode),
            start_ms: 1000 * i,
            end_ms: 1000 * i + 900,
            quote: text.into(),
        };
        let mut records = SubtitleLinks {
            names: vec![],
            titles: vec![SubtitleTitle {
                id: 1,
                title: "蓝色车票".into(),
                confirmed: false,
                revealed: (1, 2),
                lines: vec![
                    proof(1, 0, "放在这里"),
                    proof(1, 1, "别让人知道"),
                    proof(2, 0, "找到了"),
                ],
            }],
        };
        let (one, two) = (asset(1), asset(2));
        let sources = [
            (&one, src(1, "a")),
            (&one, src(1, "b")),
            (&two, src(2, "c")),
        ];
        let words = terms("车票").unwrap();
        let find = |records: &SubtitleLinks, first: &str| {
            let load = |_: &SavedSubtitle, t: &str| {
                Ok(match t {
                    "a" => data(["放在这里", first]),
                    "b" => data(["另一个版本", "别让人知道"]),
                    _ => data(["找到了", "完"]),
                })
            };
            let links = Links::build(records, &words, &sources, load).unwrap();
            let mut hits = vec![];
            for (asset, s) in &sources {
                links.find(&load(asset, &s.token).unwrap(), &s.token, &words, |i, n| {
                    hits.push((s.token.clone(), i, n))
                });
            }
            hits
        };
        assert!(find(&records, "字不同").is_empty());
        assert_eq!(
            find(&records, "别让人知道"),
            [("a".into(), 0, 1), ("a".into(), 1, 1), ("c".into(), 0, 1)]
        );
        records.titles[0].lines[2].end_ms += 1;
        assert!(find(&records, "别让人知道").is_empty());
    }
}
