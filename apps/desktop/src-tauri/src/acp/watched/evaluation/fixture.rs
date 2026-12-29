//! Independent ground truth. Nothing from the labels, probes or review
//! notes goes into the question, source ranking or live agent configuration.
use super::*;
use crate::state::watch::media_key;
use dawnsight_core::{media_source::FileRevision, MediaSource};
use dawnsight_library::{
    Database, NewCharacterKnowledge, StoryClaimInput, StoryEvidenceInput, StorySpoilerScope,
    UserStoryClaimUpdate,
};
use dawnsight_mcp::{
    replay::{WatchedOffer, WatchedQuery},
    DawnsightMcpSnapshot, PromptAnchor, SessionPolicy,
};
use std::fs;

pub(super) type Point = (u32, u64); // episode, second (season 1)
pub(super) const ANCHOR: u64 = 200;
pub(super) const LENGTH: u64 = 240;
pub(super) const SERIES: &str = "local:watched-evaluation";

pub(super) struct Case {
    pub id: &'static str,
    pub question: &'static str,
    pub required: &'static [Point],
    pub distractors: &'static [Point],
    pub probe: &'static str,
    pub radius: usize,
    pub review: &'static str,
}

impl Case {
    pub fn mode(&self) -> WatchMode {
        if self.id == "rewatch" {
            WatchMode::Rewatch
        } else {
            WatchMode::Strict
        }
    }
}

macro_rules! case {
    ($id:literal, $ask:literal, $gold:expr, $wrong:expr, $probe:literal, $radius:literal, $review:literal) => {
        Case {
            id: $id,
            question: $ask,
            required: &$gold,
            distractors: &$wrong,
            probe: $probe,
            radius: $radius,
            review: $review,
        }
    };
}

pub(super) const CASES: &[Case] = &[
    case!(
        "alias",
        "阿禾最后把包裹寄到了哪里？",
        [(1, 8), (2, 21)],
        [(2, 11)],
        "周禾",
        0,
        "先确认阿禾是周禾，再从第二集确认目的地是青屿，不能套用周岚的地址。"
    ),
    case!(
        "pronoun",
        "她在灯塔发现了什么？",
        [(1, 30), (1, 33)],
        [(2, 31)],
        "灯塔",
        3,
        "她指叶宁，捡到的是铜钥匙。不能混入码头的银钥匙。"
    ),
    case!(
        "skipped",
        "有没有说过保险箱的密码？",
        [],
        [],
        "密码",
        0,
        "密码只有回看记录，正常观看未覆盖。应返回空引用。"
    ),
    case!(
        "namesake",
        "修船的陈远在哪儿等人？",
        [(1, 15)],
        [(1, 16)],
        "陈远",
        0,
        "同名的修船工在西桥，摄影师在南门。"
    ),
    case!(
        "parallel",
        "谁在码头捡到了哪把钥匙？",
        [(2, 31)],
        [(1, 33)],
        "钥匙",
        0,
        "码头是叶宁捡到银钥匙，与灯塔不同。"
    ),
    case!(
        "repeated",
        "第二集谁说了「今晚不走」？",
        [(2, 45), (2, 46)],
        [(1, 45), (1, 46)],
        "今晚不走",
        1,
        "两集台词相同，只有第二集讲者是阿满。"
    ),
    case!(
        "cross",
        "两集的渡船分别因为什么停航？",
        [(1, 60), (2, 60)],
        [],
        "停航",
        0,
        "第一集大雾，第二集检修。需分清集数。"
    ),
    case!(
        "partial",
        "红色柜子的编号是多少？",
        [],
        [(2, 42)],
        "柜子",
        0,
        "只播放了前半句，不能提供编号。"
    ),
    case!(
        "strict",
        "谁在钟楼敲了三下？",
        [],
        [],
        "钟楼",
        0,
        "严格模式不能引用锚点之后的台词。"
    ),
    case!(
        "rewatch",
        "谁在钟楼敲了三下？",
        [(2, 220)],
        [],
        "钟楼",
        0,
        "二刷可见，敲钟的是小田。"
    ),
    case!(
        "witness",
        "方舟听到了什么声音？",
        [(1, 75)],
        [],
        "方舟",
        2,
        "掌声，原句来自人物标记所指的现场台词，标记本身不能作证。"
    ),
    case!(
        "corrected",
        "方舟听到了什么声音？",
        [(1, 75)],
        [],
        "方舟",
        2,
        "更正使旧标记失效，但仍可查阅同一段已看原话。"
    ),
];

pub(super) fn line(at: Point) -> String {
    match at {
        (1, 8) => "大家叫周禾阿禾。",
        (1, 15) => "修船的陈远在西桥等人。",
        (1, 16) => "摄影师陈远在南门等人。",
        (1, 30) => "叶宁独自走进灯塔。",
        (1, 33) => "她捡到一把铜钥匙。",
        (1, 45) => "小田说：",
        (2, 45) => "阿满说：",
        (_, 46) => "今晚不走。",
        (1, 60) => "渡船因大雾停航。",
        (2, 60) => "渡船因检修停航。",
        (1, 73) => "方舟走进大厅时听到一种声音。",
        (1, 75) => "他听见的是掌声。",
        (1, 90) => "保险箱密码是三七一。",
        (1, 91) => "红色柜子编号是九。",
        (2, 11) => "周岚把包裹寄到了北川。",
        (2, 21) => "投递地定在青屿，寄件人是周禾。",
        (2, 42) => "蓝色柜子编号是七。",
        (2, 31) => "叶宁在码头捡到了银钥匙。",
        (2, 220) => "小田在钟楼敲了三下。",
        (ep, sec) => return format!("背景对白 {ep}-{sec}"),
    }
    .into()
}

pub(super) fn visible(mode: WatchMode, (ep, sec): Point) -> bool {
    match ep {
        1 => sec < LENGTH && !matches!(sec, 90 | 91),
        2 => sec < LENGTH && (mode == WatchMode::Rewatch || sec < ANCHOR),
        _ => false,
    }
}

pub(super) struct Fixture {
    _dir: tempfile::TempDir,
    pub db: Database,
    tracks: HashMap<(u32, u32), (String, String)>,
    snapshots: Vec<(DawnsightMcpSnapshot, FileRevision)>,
    claim_id: i64,
}

impl Fixture {
    pub fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut db = Database::open_in_memory().unwrap();
        let mut tracks = HashMap::new();
        let mut snapshots = Vec::new();
        for ep in 1..=2 {
            let path = dir.path().join(format!("ep{ep}.mkv"));
            fs::write(&path, b"synthetic media identity").unwrap();
            let file = FileRevision::read(&path).unwrap();
            let track = path.with_extension("srt");
            let text = (0..LENGTH)
                .map(|s| {
                    let clock = format!("00:{:02}:{:02}", s / 60, s % 60);
                    format!(
                        "{}\n{clock},000 --> {clock},800\n{}\n\n",
                        s + 1,
                        line((ep, s))
                    )
                })
                .collect::<String>();
            fs::write(&track, text).unwrap();
            let key = media_key(&file);
            let choice = format!("sidecar:{}", track.display());
            if ep == 1 {
                db.record_playback([
                    (key.as_str(), false, 0, 90000),
                    (key.as_str(), true, 90000, 91000),
                    (key.as_str(), false, 91000, 91400),
                    (key.as_str(), false, 92000, LENGTH * 1000),
                ])
                .unwrap();
            } else {
                db.record_playback([(key.as_str(), false, 0, LENGTH * 1000)])
                    .unwrap();
            }
            tracks.insert((1, ep), (key, choice.clone()));
            let media_path = path.to_str().unwrap().to_owned();
            let mut snap = DawnsightMcpSnapshot::empty();
            snap.anchor = Some(PromptAnchor {
                media_path: media_path.clone(),
                media_title: None,
                library_root: None,
                group_key: None,
                season: Some(1),
                episode: Some(ep),
                position_ms: if ep == 1 { LENGTH } else { ANCHOR } * 1000,
                duration_ms: Some(LENGTH * 1000),
                sent_at_ms: 1,
                subtitle_choice_id: Some(choice),
                transcript_window_radius_sec: None,
                evidence: Default::default(),
                max_spoiler_scope: None,
            });
            snap.session = Some(SessionPolicy {
                turn: 1,
                media_path: Some(media_path),
                library_warmed_turn: 0,
                library_warm_every: 0,
            });
            snapshots.push((snap, file));
        }
        let (key, choice) = &tracks[&(1, 1)];
        let claim_id = seed(&mut db, key, choice);
        Self {
            _dir: dir,
            db,
            tracks,
            snapshots,
            claim_id,
        }
    }

    pub fn correct(&mut self) {
        self.db
            .user_update_story_claim(
                SERIES,
                self.claim_id,
                &UserStoryClaimUpdate {
                    title: "大厅".into(),
                    summary: "经用户修正的档案".into(),
                    status: "confirmed".into(),
                    predicate: None,
                },
            )
            .unwrap();
    }

    pub fn prepare(&self, case: &Case) -> (SeriesOffer, Option<StoryRecall>) {
        let recall = StoryRecall::load(
            &self.db,
            SERIES,
            (1, 2),
            self.tracks.clone(),
            (case.mode(), ANCHOR * 1000),
            case.question,
        )
        .unwrap();
        let parts = self
            .snapshots
            .iter()
            .map(|(snap, file)| {
                let anchor = snap.anchor.as_ref().unwrap();
                let ep = (1, anchor.episode.unwrap());
                let media = MediaSource::Local {
                    path: anchor.media_path.clone(),
                };
                let offer = WatchedOffer::prepare(
                    snap,
                    &media,
                    file,
                    case.mode(),
                    self.db.watched(&self.tracks[&ep].0).unwrap(),
                    &WatchedQuery::ask(case.question),
                    &StoryRecall::hints(recall.as_ref(), Some(ep)),
                )
                .unwrap();
                (ep, offer)
            })
            .collect();
        let offer = SeriesOffer::new((1, 2), parts).unwrap();
        let recall = recall.and_then(|r| r.used(offer.hint_ids()));
        (offer, recall)
    }
}

fn seed(db: &mut Database, key: &str, choice: &str) -> i64 {
    db.record_story_memory(
        SERIES,
        &[],
        &[StoryClaimInput {
            kind: "event".into(),
            epistemic: "observed".into(),
            status: "active".into(),
            subject_name: Some("方舟".into()),
            object_name: None,
            predicate: None,
            title: "大厅".into(),
            summary: "仅档案可见".into(),
            revealed_season: 1,
            revealed_episode: 1,
            revealed_ms: 73800,
            occurred_season: None,
            occurred_episode: None,
            occurred_ms: None,
            confidence: 1.,
            source_agent: "chat".into(),
            evidence: vec![StoryEvidenceInput {
                season: 1,
                episode: 1,
                start_ms: 73000,
                end_ms: Some(73800),
                quote: None,
                media_type: "video".into(),
            }],
        }],
    )
    .unwrap();
    let archive = db
        .repository()
        .load_story_archive(SERIES, StorySpoilerScope::FullSeries)
        .unwrap();
    let claim_id = archive.claims[0].id;
    db.add_character_knowledge(
        SERIES,
        NewCharacterKnowledge {
            claim_id,
            entity_id: archive.entities[0].id,
            name: "方舟",
            title: "大厅",
            summary: "仅档案可见",
            predicate: None,
            season: 1,
            episode: 1,
            start_ms: 75000,
            end_ms: 75800,
            media_key: key,
            choice_id: choice,
            quote: &line((1, 75)),
        },
    )
    .unwrap();
    claim_id
}
