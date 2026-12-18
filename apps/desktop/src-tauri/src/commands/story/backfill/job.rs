//! The durable unit is a verified block, not an ACP transcript. Only the
//! original episode transaction may publish claims or a completion receipt.
use super::*;
use crate::acp::watched::Lease;
use analysis::{Batch, Language, Purpose};
use dawnsight_library::StoryClaimInput;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Options {
    pub(super) profiles: AgentProfilesHint,
    pub(super) model_id: Option<String>,
    #[serde(default)]
    language: Language,
    #[serde(default)]
    pub(super) review: bool,
    pub(super) approval: Option<Approval>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Approval {
    digest: String,
    keep: Vec<usize>,
}

#[derive(Clone, Serialize)]
pub(super) struct Review {
    digest: String,
    items: Vec<Item>,
}
#[derive(Clone, Serialize)]
struct Item {
    title: String,
    summary: String,
    names: Vec<String>,
    quotes: Vec<(u64, String)>,
}

fn digest(data: impl Serialize) -> Result<String> {
    Ok(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&data).map_err(|_| storage())?)
    ))
}

fn approve(claims: &mut Vec<StoryClaimInput>, approval: &Approval, key: &str) -> Result<()> {
    let keep: BTreeSet<_> = approval.keep.iter().copied().collect();
    if key != approval.digest
        || keep.len() != approval.keep.len()
        || keep.last().is_some_and(|&i| i >= claims.len())
        || (keep.is_empty() && !claims.is_empty())
    {
        return Err(AcpError::bad_request("待审核剧情已变化，请重新核对"));
    }
    let mut index = 0;
    claims.retain(|_| {
        index += 1;
        keep.contains(&(index - 1))
    });
    Ok(())
}

pub(super) struct Job<'a> {
    pub lease: &'a Lease,
    pub db: &'a Database,
    pub check: &'a dyn Fn(&Database) -> Result<()>,
    pub send: &'a dyn Fn(&Progress) -> Result<()>,
    pub asset: AnalysisTrack<'a>,
    pub track: &'a Track,
}

impl Job<'_> {
    pub fn run(
        &self,
        options: &Options,
        selection: &Selection,
        cues: &[SubtitleCueInput],
        progress: &mut Progress,
        approval: Option<&Approval>,
    ) -> Result<Vec<StoryClaimInput>> {
        let t = &self.asset;
        let (first, last) = inspect::span(cues);
        if let Some(sample) = selection.sample_hash.as_deref() {
            if sample != t.hash {
                return Err(stale());
            }
        } else if self.track.suspect
            || inspect::sparse(
                cues.len(),
                Some(last.saturating_sub(first)),
                self.track.duration_ms,
            )
        {
            return Err(AcpError::bad_request(
                "这条字幕可能不完整，请预览后确认或更换字幕",
            ));
        }
        let purpose = if self.track.relations_only {
            Purpose::Relations
        } else {
            Purpose::Full
        };
        let blocks = analysis::chunks(cues)?;
        progress.blocks = blocks.len();
        let mut session = self
            .lease
            .episode_session(&options.profiles, options.model_id.as_deref())?;
        // Canonicalize the profile's environment. No credentials or paths in the key.
        let mut profile = session.profile.clone();
        let env = std::mem::take(&mut profile.env)
            .into_iter()
            .collect::<std::collections::BTreeMap<_, _>>();
        let run = digest((
            "story-backfill.v3",
            profile,
            env,
            &options.model_id,
            options.language,
            self.track.relations_only,
            blocks.iter().map(|b| b.len()).collect::<Vec<_>>(),
        ))?;
        let repo = self.db.repository();
        (self.check)(self.db)?;
        if selection.restart {
            if approval.is_some() {
                return Err(stale());
            }
            repo.discard_backfill(t.series, Some((t.season, t.episode)), Some(t.version))
                .map_err(|_| storage())?;
        }
        let mut claims = vec![];
        let mut verified = Sha256::new();
        for (i, block) in blocks.iter().enumerate() {
            (self.check)(self.db)?;
            progress.block = i + 1;
            progress.issue = None;
            progress.attempt = 0;
            let mut batch = Batch::default();
            if let Some(saved) = repo.backfill_part(t, &run, i + 1).map_err(|_| storage())? {
                batch
                    .accept(t.season, t.episode, block, &saved, purpose)
                    .map_err(|_| AcpError::bad_request("草稿未通过原文核验，请选择重新分析本集"))?;
                progress.reused += 1;
            } else {
                if approval.is_some() {
                    return Err(stale());
                }
                let mut message = analysis::localized(
                    purpose,
                    t.season,
                    t.episode,
                    i + 1,
                    blocks.len(),
                    block,
                    options.language,
                );
                for attempt in 1..=3 {
                    progress.attempt = attempt;
                    (self.send)(progress)?;
                    (self.check)(self.db)?;
                    let output = session.prompt(message)?;
                    progress.spend = self.lease.spend();
                    (self.check)(self.db)?;
                    match batch.accept(t.season, t.episode, block, &output, purpose) {
                        Ok(()) => break,
                        Err(issue) => {
                            tracing::warn!(
                                season = t.season,
                                episode = t.episode,
                                block = i + 1,
                                attempt,
                                accepted = batch.claims.len(),
                                %issue,
                                "backfill validation failed"
                            );
                            progress.issue = Some(issue.clone());
                            if attempt == 3 {
                                (self.send)(progress)?;
                                return Err(AcpError::bad_request(
                                    "两次修复后仍未通过核验，本集未入库。可换轨或换模型重试",
                                ));
                            }
                            message = batch.repair(&issue, block.len());
                        }
                    }
                }
                repo.put_backfill_part(t, &run, i + 1, &batch.encode())
                    .map_err(|_| storage())?;
            }
            verified.update(Sha256::digest(batch.encode()));
            claims.extend(batch.claims);
            progress.accepted = claims.len();
            progress.verified = i + 1;
            progress.issue = None;
            progress.attempt = 0;
            (self.send)(progress)?;
        }
        drop(session);
        if !self.track.relations_only && claims.is_empty() {
            return Err(AcpError::bad_request(
                "模型没有提取出可核验的剧情，本集未入库。请检查字幕或选择重新分析本集",
            ));
        }
        if options.review {
            let key = digest((
                &self.track.token,
                t.hash,
                run,
                format!("{:x}", verified.finalize()),
            ))?;
            if let Some(approval) = approval {
                approve(&mut claims, approval, &key)?;
            } else {
                progress.review = Some(Review {
                    digest: key,
                    items: claims
                        .iter()
                        .map(|c| Item {
                            title: c.title.clone(),
                            summary: c.summary.clone(),
                            names: [&c.subject_name, &c.predicate, &c.object_name]
                                .into_iter()
                                .filter_map(Clone::clone)
                                .collect(),
                            quotes: c
                                .evidence
                                .iter()
                                .filter_map(|e| Some((e.start_ms, e.quote.clone()?)))
                                .collect(),
                        })
                        .collect(),
                });
            }
        }
        Ok(claims)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_matching_non_duplicate_review_indices_are_allowed() {
        let cues = [SubtitleCueInput {
            cue_index: 0,
            start_ms: 0,
            end_ms: 500,
            text: "Min left.".into(),
        }];
        let mut claims=analysis::verify(1,1,&cues,r#"{"memories":[{"kind":"event","lines":[1],"title":"出发","summary":"出发了"},{"kind":"fact","lines":[1],"title":"离开","summary":"走了"}]}"#).unwrap();
        for (key, keep) in [
            ("old", vec![0]),
            ("current", vec![1, 1]),
            ("current", vec![2]),
            ("current", vec![]),
        ] {
            assert!(approve(
                &mut claims,
                &Approval {
                    digest: key.into(),
                    keep
                },
                "current"
            )
            .is_err());
        }
        approve(
            &mut claims,
            &Approval {
                digest: "current".into(),
                keep: vec![1],
            },
            "current",
        )
        .unwrap();
        assert_eq!(claims.len(), 1);
        assert_eq!(claims[0].title, "离开");
    }
}
