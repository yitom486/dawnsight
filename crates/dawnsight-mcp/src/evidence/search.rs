//! Only the selected track's playback order and Unicode lowercase forms are
//! reusable. Each request applies its own duration, search and paging rules.
use super::{cited_cue, ordered_cues, text_result, Cue, SearchArgs, MAX_CONTEXT, MAX_SEARCH_PAGE};
use memchr::memmem::Finder;
use serde_json::{json, Value};

struct Line {
    source: usize,
    // Most Chinese dialogue is already unchanged after Unicode lowercasing.
    // In that case keep only the position of the original text.
    lowercase: Option<Box<str>>,
}

pub(crate) struct SearchIndex {
    lines: Vec<Line>,
}

impl SearchIndex {
    pub(super) fn build(cues: &[Cue], budget: usize) -> Option<Self> {
        if cues.len() > budget / size_of::<Line>() {
            return None;
        }
        let mut lines = Vec::with_capacity(cues.len());
        let mut left = budget.checked_sub(lines.capacity() * size_of::<Line>())?;
        for (source, cue) in cues.iter().enumerate() {
            if !super::valid_cue(cue) {
                continue;
            }
            let text = cue.text.to_lowercase();
            let lowercase = if text == cue.text {
                None
            } else {
                left = left.checked_sub(text.len())?;
                Some(text.into_boxed_str())
            };
            lines.push(Line { source, lowercase });
        }
        // The source position breaks ties exactly as the uncached stable sort.
        lines.sort_unstable_by_key(|line| {
            let cue = &cues[line.source];
            (cue.start_ms, cue.end_ms, line.source)
        });
        Some(Self { lines })
    }
}

pub(super) fn run(
    cues: &[Cue],
    index: Option<&SearchIndex>,
    duration: Option<u64>,
    scope: Option<&crate::PromptAnchor>,
    args: &SearchArgs,
    hit: impl FnMut(&Cue),
) -> Result<Value, String> {
    let through = scope.map_or(u64::MAX, crate::PromptAnchor::raw_cue_limit_ms);
    if let Some(index) = index {
        let lines = &index.lines;
        let count = duration.map_or(lines.len(), |end| {
            lines.partition_point(|line| cues[line.source].start_ms < end)
        });
        // Overlapping subtitles need not be sorted by end. Filter before
        // counting, paging and attaching neighbors, including on cache hits.
        let visible: Vec<_> = lines[..count]
            .iter()
            .filter(|line| cues[line.source].end_ms <= through)
            .collect();
        let source = |line: &&Line| &cues[line.source];
        page(
            &visible,
            source,
            |line, finder| {
                let text = line
                    .lowercase
                    .as_deref()
                    .unwrap_or_else(|| source(line).text.as_str());
                finder.find(text.as_bytes()).is_some()
            },
            scope,
            args,
            hit,
        )
    } else {
        page(
            &ordered_cues(cues, duration)
                .into_iter()
                .filter(|c| c.end_ms <= through)
                .collect::<Vec<_>>(),
            |cue| *cue,
            |cue, finder| finder.find(cue.text.to_lowercase().as_bytes()).is_some(),
            scope,
            args,
            hit,
        )
    }
}

fn page<'a, T>(
    lines: &[T],
    source: impl Fn(&T) -> &'a Cue,
    contains: impl Fn(&T, &Finder<'_>) -> bool,
    scope: Option<&crate::PromptAnchor>,
    args: &SearchArgs,
    mut hit: impl FnMut(&Cue),
) -> Result<Value, String> {
    let query = args.query.trim();
    let offset = args.offset.unwrap_or(0);
    let limit = args.limit.unwrap_or(6).clamp(1, MAX_SEARCH_PAGE);
    let context = args.context_lines.unwrap_or(1).min(MAX_CONTEXT);
    let needle = query.to_lowercase();
    // Prepare the UTF-8 literal once for the entire request, never per line.
    let finder = Finder::new(&needle);
    let mut total = 0;
    let mut matches = Vec::new();
    let cite = |line: &T| cited_cue(source(line), scope);
    for (i, line) in lines.iter().enumerate() {
        if !contains(line, &finder) {
            continue;
        }
        if total >= offset && matches.len() < limit {
            hit(source(line));
            matches.push(json!({
                "hit": cite(line),
                "before": lines[i.saturating_sub(context)..i].iter().map(cite).collect::<Vec<_>>(),
                "after": lines[i + 1..(i + 1 + context).min(lines.len())].iter().map(cite).collect::<Vec<_>>(),
            }));
        }
        total += 1;
    }
    let next = offset.saturating_add(matches.len());
    text_result(&json!({
        "query": query, "totalMatches": total, "matches": matches,
        "nextOffset": (next < total).then_some(next),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(index: u32, start_ms: u64, end_ms: u64, text: &str) -> Cue {
        Cue {
            index,
            start_ms,
            end_ms,
            text: text.to_owned(),
        }
    }

    #[test]
    fn indexed_queries_match_full_scan_across_durations_pages_and_unicode() {
        let cues = [
            line(0, 500, 501, "END"),
            line(1, 200, 320, "Go again"),
            line(2, 100, 700, "İstanbul ΟΣ"),
            line(3, 200, 300, "GO 中文"),
            line(4, 200, 300, "go 继续"),
            line(5, 205, 205, "go"),
            line(6, 205, 204, "go invalid"),
            line(7, 400, 405, "  \t\n"),
        ];
        let index = SearchIndex::build(&cues, 4096).unwrap();
        let check = |query: &str, duration, offset, context| {
            let args = SearchArgs {
                query: query.to_owned(),
                offset: Some(offset),
                limit: Some(2),
                context_lines: Some(context),
            };
            let read = |index| {
                let mut hits = Vec::new();
                let result = run(&cues, index, duration, None, &args, |cue| {
                    hits.push(cue.index)
                })
                .unwrap();
                let payload: Value =
                    serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
                (payload, hits)
            };
            let cached = read(Some(&index));
            assert_eq!(cached, read(None));
            cached
        };
        let (first, hits) = check(" GO ", Some(205), 0, 2);
        assert_eq!(hits, [3, 4]);
        assert_eq!(first["totalMatches"], 3);
        assert_eq!(first["nextOffset"], 2);
        assert_eq!(first["matches"][0]["hit"]["text"], "GO 中文");
        assert_eq!(first["matches"][1]["after"].as_array().unwrap().len(), 1);
        assert_eq!(check("go", None, 2, 2).1, [1, 5]);
        assert_eq!(check("GO", Some(200), 0, 0).0["totalMatches"], 0);
        assert_eq!(check("i\u{307}stanbul ος", Some(101), 0, 0).1, [2]);
        assert_eq!(check("继续", None, 0, 1).1, [4]);
        assert_eq!(check("end", Some(500), 0, 1).0["totalMatches"], 0);
        assert!(check("GO", None, usize::MAX, 1).1.is_empty());
    }

    #[test]
    fn budget_covers_rows_and_unicode_expansion_but_unchanged_text_is_borrowed() {
        let cues = [line(1, 0, 1, "不变"), line(2, 1, 2, "İ")];
        let rows = cues.len() * size_of::<Line>();
        let required = rows + "i\u{307}".len();
        assert!(SearchIndex::build(&cues, rows - 1).is_none());
        assert!(SearchIndex::build(&cues, required - 1).is_none());
        let index = SearchIndex::build(&cues, required).unwrap();
        assert!(index.lines[0].lowercase.is_none());
        assert_eq!(index.lines[1].lowercase.as_deref(), Some("i\u{307}"));
    }
}
