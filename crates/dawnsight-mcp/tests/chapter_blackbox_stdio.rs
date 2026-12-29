use std::fs::{self, File};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use dawnsight_library::{
    Database, NewAgentAttempt, NewAgentTask, NewChapter, NewEpisode, NewSeries,
};
use dawnsight_mcp::{
    write_chapter_task_snapshot, AgentCapabilities, ChapterTaskContext, DawnsightMcpSnapshot,
    OnlineMediaSnapshot, PromptAnchor,
};
use dawnsight_subtitle::model::{Cue, SubtitleChoice, SubtitleSource, Transcript};
use serde::Serialize;
use serde_json::{json, Value};

static NEXT_FIXTURE_ID: AtomicU64 = AtomicU64::new(1);
const DELAY_ENV: &str = "DAWNSIGHT_CHAPTER_BLACKBOX_DELAY_MS";
const ARTIFACT_DIR_ENV: &str = "DAWNSIGHT_CHAPTER_BLACKBOX_ARTIFACT_DIR";
const CAPTURE_FIXTURE_ENV: &str = "DAWNSIGHT_MCP_TEST_CAPTURE_FIXTURE_DIR";
const SERVER_DIAGNOSTIC_ENV: &str = "DAWNSIGHT_MCP_DIAGNOSTIC_LOG";
const FRAME_JPEG: &[u8] = b"\xff\xd8\xff\xe0\0\x10JFIF\0\x01\x01\0\0\x01\0\x01\0\0\xff\xdb\0\x43\0\x08\x06\x06\x07\x06\x05\x08\x07\x07\x07\x09\x09\x08\x0a\x0c\x14\x0d\x0c\x0b\x0b\x0c\x19\x12\x13\x0f\x14\x1d\x1a\x1f\x1e\x1d\x1a\x1c\x1c\x20\x24\x2e\x27\x20\x22\x2c\x23\x1c\x1c\x28\x37\x29\x2c\x30\x31\x34\x34\x34\x34\x34\x34\x34\x34\x34\x34\x34\x34\x34\x34\x34\x34\x34\x34\x34\x34\x34\x34\x34\x34\x34\x34\x34\x34\x34\x34\x34\x34\x34\x34\x34\x34\x34\x34\x34\x34\xff\xc0\0\x11\x08\0\x01\0\x01\x01\x01\x11\0\0\x01\x11\0\0\xff\xc4\0\x14\0\x01\x01\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\xff\xc4\0\x14\x10\x01\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\xff\xda\0\x08\x01\x01\0\0\x3f\0\xd2\xcf\x20\xff\xd9";

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
struct LogEvent {
    scenario: String,
    task_id: i64,
    attempt_id: i64,
    turn: u32,
    phase: String,
    tool: Option<String>,
    elapsed_ms: u128,
    delay_ms: u64,
    final_status: Option<String>,
    failure_reason: Option<String>,
}

struct JsonlLog {
    path: PathBuf,
    file: File,
    scenario_started: Instant,
    scenario: String,
    task_id: i64,
    attempt_id: i64,
}

struct LogDetails<'a> {
    turn: u32,
    phase: &'a str,
    tool: Option<&'a str>,
    elapsed_ms: u128,
    delay_ms: u64,
    final_status: Option<&'a str>,
    failure_reason: Option<&'a str>,
}

impl JsonlLog {
    fn new(root: &Path, scenario: &str, task_id: i64, attempt_id: i64) -> Self {
        let path = root.join(format!("{scenario}.jsonl"));
        let file = File::create(&path).unwrap_or_else(|error| panic!("create JSONL log: {error}"));
        Self {
            path,
            file,
            scenario_started: Instant::now(),
            scenario: scenario.to_owned(),
            task_id,
            attempt_id,
        }
    }

    fn event(&mut self, details: LogDetails<'_>) {
        let event = LogEvent {
            scenario: self.scenario.clone(),
            task_id: self.task_id,
            attempt_id: self.attempt_id,
            turn: details.turn,
            phase: details.phase.to_owned(),
            tool: details.tool.map(str::to_owned),
            elapsed_ms: details.elapsed_ms,
            delay_ms: details.delay_ms,
            final_status: details.final_status.map(str::to_owned),
            failure_reason: details.failure_reason.map(str::to_owned),
        };
        let line =
            serde_json::to_string(&event).unwrap_or_else(|error| panic!("encode JSONL: {error}"));
        writeln!(self.file, "{line}").unwrap_or_else(|error| panic!("write JSONL: {error}"));
        self.file
            .flush()
            .unwrap_or_else(|error| panic!("flush JSONL: {error}"));
    }

    fn final_status(&mut self, turn: u32, status: &str, reason: Option<&str>) {
        self.event(LogDetails {
            turn,
            phase: "scenario",
            tool: None,
            elapsed_ms: self.scenario_started.elapsed().as_millis(),
            delay_ms: 0,
            final_status: Some(status),
            failure_reason: reason,
        });
        if let Some(artifact_dir) = std::env::var_os(ARTIFACT_DIR_ENV)
            .map(PathBuf::from)
            .filter(|path| !path.as_os_str().is_empty())
        {
            fs::create_dir_all(&artifact_dir)
                .unwrap_or_else(|error| panic!("create artifact directory: {error}"));
            let destination = artifact_dir.join(format!("{}.jsonl", self.scenario));
            fs::copy(&self.path, &destination)
                .unwrap_or_else(|error| panic!("copy JSONL artifact: {error}"));
        }
    }
}

struct Fixture {
    root: PathBuf,
    snapshot_path: PathBuf,
    database_path: PathBuf,
    capture_dir: PathBuf,
    context: ChapterTaskContext,
    foreign_chapter_id: i64,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn fixture(scenario: &str) -> Fixture {
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let sequence = NEXT_FIXTURE_ID.fetch_add(1, Ordering::Relaxed);
    let root = std::env::temp_dir().join(format!(
        "dawnsight-chapter-blackbox-{scenario}-{}-{sequence}-{nonce}",
        std::process::id()
    ));
    fs::create_dir_all(&root).unwrap_or_else(|error| panic!("fixture root: {error}"));
    let database_path = root.join("chapters.sqlite3");
    let media_path = root.join("Fixture.Show.S01E01.mp4");
    let second_media_path = root.join("Fixture.Show.S01E02.mp4");
    let snapshot_path = root.join(".dawnsight").join("chapter-agent-context.json");
    let capture_dir = root.join("fixed-frames");
    fs::write(&media_path, b"deterministic test media input")
        .unwrap_or_else(|error| panic!("media fixture: {error}"));
    fs::write(
        &second_media_path,
        b"deterministic test media input episode two",
    )
    .unwrap_or_else(|error| panic!("second media fixture: {error}"));
    write_subtitle_fixture(
        &media_path,
        "固定字幕：门在雨夜打开。",
        "固定字幕：固定角色决定继续调查。",
    );
    write_subtitle_fixture(
        &second_media_path,
        "固定字幕：固定角色在图书馆出现。",
        "固定字幕：调查进入下一阶段。",
    );
    fs::create_dir_all(&capture_dir).unwrap_or_else(|error| panic!("capture fixture: {error}"));
    fs::write(capture_dir.join("frame.jpg"), FRAME_JPEG)
        .unwrap_or_else(|error| panic!("JPEG fixture: {error}"));
    write_library_fixture(&root, &media_path, &second_media_path);

    let (task_id, attempt_id, episode_id, foreign_chapter_id) = {
        let database = Database::open(&database_path)
            .unwrap_or_else(|error| panic!("database: {}", error.message));
        let repository = database.repository();
        let series_id = repository
            .insert_series(&NewSeries::new(
                "fixture-series",
                "Fixture series",
                "blackbox",
            ))
            .unwrap_or_else(|error| panic!("series: {}", error.message));
        let mut episode = NewEpisode::new(series_id, "s01e01", "blackbox");
        episode.duration_ms = Some(12_000);
        let episode_id = repository
            .insert_episode(&episode)
            .unwrap_or_else(|error| panic!("episode: {}", error.message));
        let mut task = NewAgentTask::new(
            "blackbox-chapter-task",
            "chapter_generation",
            "chapter-agent.v1",
        );
        task.episode_id = Some(episode_id);
        task.status = "running".to_owned();
        let task_id = repository
            .insert_agent_task(&task)
            .unwrap_or_else(|error| panic!("agent task: {}", error.message));
        let attempt_id = repository
            .insert_agent_attempt(&NewAgentAttempt::new(
                task_id,
                1,
                "initial",
                "running",
                "chapter-agent.v1",
                1,
            ))
            .unwrap_or_else(|error| panic!("agent attempt: {}", error.message));

        let mut foreign_episode = NewEpisode::new(series_id, "s01e99", "blackbox");
        foreign_episode.duration_ms = Some(12_000);
        let foreign_episode_id = repository
            .insert_episode(&foreign_episode)
            .unwrap_or_else(|error| panic!("foreign episode: {}", error.message));
        let foreign_chapter_id = repository
            .insert_chapter(&NewChapter::new(
                foreign_episode_id,
                "foreign-chapter",
                0,
                4_000,
                "fixture",
            ))
            .unwrap_or_else(|error| panic!("foreign chapter: {}", error.message));
        (task_id, attempt_id, episode_id, foreign_chapter_id)
    };

    let choice_id = "fixture:zh".to_owned();
    let context = ChapterTaskContext {
        task_id,
        attempt_id,
        episode_id,
        database_path: database_path.to_string_lossy().into_owned(),
        media_path: media_path.to_string_lossy().into_owned(),
        duration_ms: 12_000,
        spoiler_boundary: "episode".to_owned(),
        prompt_version: "chapter-agent.v1".to_owned(),
    };
    let snapshot = DawnsightMcpSnapshot {
        anchor: Some(PromptAnchor {
            media_path: media_path.to_string_lossy().into_owned(),
            media_title: Some("Deterministic fixture".to_owned()),
            library_root: None,
            group_key: None,
            season: Some(1),
            episode: Some(1),
            position_ms: 2_000,
            duration_ms: Some(12_000),
            sent_at_ms: 1,
            subtitle_choice_id: Some(choice_id.clone()),
            transcript_window_radius_sec: Some(3),
            evidence: Default::default(),
            max_spoiler_scope: None,
        }),
        capabilities: Some(AgentCapabilities {
            vision_capable: true,
            subtitle_workshop_enabled: false,
            video_annotations_enabled: false,
        }),
        online: Some(OnlineMediaSnapshot {
            media_id: "fixture-media".to_owned(),
            title: Some("Deterministic fixture".to_owned()),
            duration_ms: Some(12_000),
            webpage_url: None,
            extractor: None,
            chapters: vec![dawnsight_media::MediaChapter {
                id: 1,
                start_ms: 0,
                end_ms: Some(4_000),
                title: Some("开场".to_owned()),
            }],
            subtitles: vec![SubtitleChoice {
                id: choice_id.clone(),
                source: SubtitleSource::Sidecar,
                label: "固定中文".to_owned(),
                supported: true,
                stream_index: None,
                external_path: None,
                codec_name: Some("srt".to_owned()),
                language: Some("zh-CN".to_owned()),
            }],
            transcript: Some(Transcript {
                source_path: "fixture.srt".to_owned(),
                choice_id,
                stream_index: None,
                language: Some("zh-CN".to_owned()),
                codec_name: Some("srt".to_owned()),
                cues: vec![
                    Cue {
                        index: 0,
                        start_ms: 500,
                        end_ms: 1_500,
                        text: "固定字幕：门在雨夜打开。".to_owned(),
                    },
                    Cue {
                        index: 1,
                        start_ms: 2_000,
                        end_ms: 3_000,
                        text: "固定字幕：两人决定继续调查。".to_owned(),
                    },
                ],
            }),
        }),
        ..DawnsightMcpSnapshot::empty()
    };
    write_chapter_task_snapshot(&snapshot_path, &snapshot, &context)
        .unwrap_or_else(|error| panic!("chapter snapshot: {error}"));
    Fixture {
        root,
        snapshot_path,
        database_path,
        capture_dir,
        context,
        foreign_chapter_id,
    }
}

const FIXTURE_GROUP_KEY: &str = "fixture-series";

fn write_subtitle_fixture(media_path: &Path, first: &str, second: &str) {
    let subtitle_path = media_path.with_extension("srt");
    let contents = format!(
        "1\n00:00:00,500 --> 00:00:01,500\n{first}\n\n2\n00:00:02,000 --> 00:00:03,000\n{second}\n"
    );
    fs::write(subtitle_path, contents).unwrap_or_else(|error| panic!("subtitle fixture: {error}"));
}

fn write_library_fixture(root: &Path, first_media: &Path, second_media: &Path) {
    let dawnsight_dir = root.join(".dawnsight");
    let groups_dir = dawnsight_dir.join("groups");
    fs::create_dir_all(&groups_dir).unwrap_or_else(|error| panic!("library fixture: {error}"));
    let first_relative = first_media
        .strip_prefix(root)
        .unwrap_or_else(|error| panic!("first media relative path: {error}"))
        .to_string_lossy()
        .replace('\\', "/");
    let second_relative = second_media
        .strip_prefix(root)
        .unwrap_or_else(|error| panic!("second media relative path: {error}"))
        .to_string_lossy()
        .replace('\\', "/");
    let index = json!({
        "schemaVersion": 1,
        "root": root.to_string_lossy(),
        "updatedAtMs": 1,
        "files": [
            {
                "relativePath": first_relative,
                "fileName": first_media.file_name().unwrap().to_string_lossy(),
                "sizeBytes": 1,
                "modifiedAtMs": 1,
                "groupKey": FIXTURE_GROUP_KEY,
                "season": 1,
                "episode": 1
            },
            {
                "relativePath": second_relative,
                "fileName": second_media.file_name().unwrap().to_string_lossy(),
                "sizeBytes": 1,
                "modifiedAtMs": 1,
                "groupKey": FIXTURE_GROUP_KEY,
                "season": 1,
                "episode": 2
            }
        ],
        "groups": [{
            "key": FIXTURE_GROUP_KEY,
            "displayName": "Fixture series",
            "kind": "series",
            "files": [first_relative, second_relative],
            "resolution": { "state": "matched", "tmdbId": 1, "mediaType": "tv" }
        }]
    });
    fs::write(
        dawnsight_dir.join("index.json"),
        serde_json::to_string_pretty(&index)
            .unwrap_or_else(|error| panic!("encode library index: {error}")),
    )
    .unwrap_or_else(|error| panic!("write library index: {error}"));

    let group_dir = groups_dir.join(format!(
        "{FIXTURE_GROUP_KEY}-{:08x}",
        fixture_group_hash(FIXTURE_GROUP_KEY)
    ));
    fs::create_dir_all(&group_dir).unwrap_or_else(|error| panic!("metadata fixture: {error}"));
    let metadata =
        |kind: &str, title: &str, season: Option<u32>, episode: Option<u32>, overview: &str| {
            json!({
                "schemaVersion": 2,
                "kind": kind,
                "tmdbId": 1,
                "seriesTmdbId": 1,
                "title": title,
                "originalTitle": null,
                "originalLanguage": "zh",
                "titleZh": title,
                "overview": overview,
                "year": 2026,
                "season": season,
                "episode": episode,
                "genres": ["drama"],
                "cast": [],
                "creators": ["Fixture creator"],
                "network": null,
                "status": "ended",
                "updatedAtMs": 1
            })
        };
    for (file_name, value) in [
        (
            "series.json",
            metadata("series", "Fixture series", None, None, "Fixture overview"),
        ),
        (
            "S01E01.json",
            metadata(
                "episode",
                "Fixture episode one",
                Some(1),
                Some(1),
                "Episode one",
            ),
        ),
        (
            "S01E02.json",
            metadata(
                "episode",
                "Fixture episode two",
                Some(1),
                Some(2),
                "Episode two",
            ),
        ),
    ] {
        fs::write(
            group_dir.join(file_name),
            serde_json::to_string_pretty(&value)
                .unwrap_or_else(|error| panic!("encode metadata: {error}")),
        )
        .unwrap_or_else(|error| panic!("write metadata: {error}"));
    }
}

fn fixture_group_hash(value: &str) -> u32 {
    value.bytes().fold(0x811c9dc5, |hash, byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x01000193)
    })
}

struct McpDriver {
    modern: bool,
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    turn: u32,
    delay_ms: u64,
}

impl McpDriver {
    fn spawn(fixture: &Fixture, log: &mut JsonlLog) -> Self {
        Self::spawn_with_profile(fixture, log, "chat")
    }

    fn spawn_with_profile(fixture: &Fixture, log: &mut JsonlLog, profile: &str) -> Self {
        Self::spawn_profile_with_video(fixture, log, profile, false)
    }

    fn spawn_profile_with_video(
        fixture: &Fixture,
        log: &mut JsonlLog,
        profile: &str,
        video: bool,
    ) -> Self {
        Self::spawn_with_capture(fixture, log, profile, video, true)
    }

    fn spawn_with_capture(
        fixture: &Fixture,
        log: &mut JsonlLog,
        profile: &str,
        video: bool,
        use_recorded_frames: bool,
    ) -> Self {
        Self::spawn_configured(fixture, log, profile, video, use_recorded_frames, None)
    }

    fn spawn_configured(
        fixture: &Fixture,
        log: &mut JsonlLog,
        profile: &str,
        video: bool,
        use_recorded_frames: bool,
        host_display: Option<&str>,
    ) -> Self {
        let diagnostic_path = fixture.root.join("dawnsight-mcp-diagnostic.log");
        let mut command = Command::new(env!("CARGO_BIN_EXE_dawnsight-mcp-stdio-test-server"));
        command
            .arg("--dawnsight-mcp")
            .env("DAWNSIGHT_MCP_CONTEXT_FILE", &fixture.snapshot_path)
            .env("DAWNSIGHT_MCP_TOOL_PROFILE", profile)
            .env_remove(dawnsight_mcp::HOST_CHAT_DISPLAY_ENV)
            .env(dawnsight_mcp::DATABASE_PATH_ENV, &fixture.database_path)
            .env(
                dawnsight_mcp::VIDEO_CLIPS_ENV,
                if video { "1" } else { "0" },
            )
            .env(SERVER_DIAGNOSTIC_ENV, &diagnostic_path)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        if let Some(value) = host_display {
            command.env(dawnsight_mcp::HOST_CHAT_DISPLAY_ENV, value);
        }
        if use_recorded_frames {
            command.env(CAPTURE_FIXTURE_ENV, &fixture.capture_dir);
        } else {
            command.env_remove(CAPTURE_FIXTURE_ENV);
        }
        let mut child = command
            .spawn()
            .unwrap_or_else(|error| panic!("spawn MCP server: {error}"));
        let stdin = child.stdin.take().unwrap_or_else(|| panic!("MCP stdin"));
        let stdout = child.stdout.take().unwrap_or_else(|| panic!("MCP stdout"));
        let delay_ms = std::env::var(DELAY_ENV)
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(0);
        log.event(LogDetails {
            turn: 0,
            phase: "server_spawn",
            tool: None,
            elapsed_ms: 0,
            delay_ms: 0,
            final_status: None,
            failure_reason: None,
        });
        Self {
            modern: true,
            child,
            stdin,
            stdout: BufReader::new(stdout),
            turn: 0,
            delay_ms,
        }
    }

    fn request(
        &mut self,
        method: &str,
        params: Value,
        phase: &str,
        tool: Option<&str>,
        log: &mut JsonlLog,
    ) -> Value {
        self.turn += 1;
        let id = self.turn;
        if self.delay_ms > 0 {
            std::thread::sleep(Duration::from_millis(self.delay_ms));
        }
        let started = Instant::now();
        let mut params = params;
        if self.modern && params.get("_meta").is_none() {
            params["_meta"] = json!({
                "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                "io.modelcontextprotocol/clientCapabilities": {}
            });
        }
        let request = json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params });
        let line = serde_json::to_string(&request)
            .unwrap_or_else(|error| panic!("encode request: {error}"));
        writeln!(self.stdin, "{line}").unwrap_or_else(|error| panic!("write MCP request: {error}"));
        self.stdin
            .flush()
            .unwrap_or_else(|error| panic!("flush MCP request: {error}"));
        let mut response_line = String::new();
        self.stdout
            .read_line(&mut response_line)
            .unwrap_or_else(|error| panic!("read MCP response: {error}"));
        let response: Value = serde_json::from_str(&response_line)
            .unwrap_or_else(|error| panic!("decode MCP response: {error}: {response_line}"));
        assert_eq!(
            response.get("id").and_then(Value::as_i64),
            Some(i64::from(id))
        );
        if self.modern && response.get("result").is_some() {
            assert_eq!(response["result"]["resultType"], "complete");
            assert_eq!(
                response["result"]["_meta"]["io.modelcontextprotocol/serverInfo"]["name"],
                "dawnsight"
            );
        }
        let elapsed_ms = started.elapsed().as_millis();
        log.event(LogDetails {
            turn: self.turn,
            phase,
            tool,
            elapsed_ms,
            delay_ms: self.delay_ms,
            final_status: None,
            failure_reason: None,
        });
        response
    }

    fn initialize(&mut self, log: &mut JsonlLog) -> Value {
        if self.modern {
            let discovery = self.request("server/discover", json!({}), "discover", None, log);
            assert_eq!(discovery["result"]["supportedVersions"][0], "2026-07-28");
            assert!(discovery["result"]["capabilities"]["tools"].is_object());
            return self.request("tools/list", json!({}), "tools_list", None, log);
        }
        let initialize = self.request(
            "initialize",
            json!({
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": { "name": "chapter-blackbox-mock-agent", "version": "1" }
            }),
            "initialize",
            None,
            log,
        );
        assert!(
            initialize.get("result").is_some(),
            "initialize failed: {initialize}"
        );
        self.notify("notifications/initialized", json!({}), "initialized", log);
        self.request("tools/list", json!({}), "tools_list", None, log)
    }

    fn initialize_and_list(&mut self, log: &mut JsonlLog) -> Value {
        let listed = self.initialize(log);
        let tools = listed["result"]["tools"]
            .as_array()
            .unwrap_or_else(|| panic!("tools/list failed: {listed}"));
        for name in [
            "dawnsight_create_chapter_outline",
            "dawnsight_capture_chapter_evidence",
            "dawnsight_update_chapter_draft",
            "dawnsight_finalize_chapter_task",
        ] {
            assert!(
                tools.iter().any(|tool| tool["name"] == name),
                "missing {name} in tools/list"
            );
        }
        listed
    }

    fn notify(&mut self, method: &str, params: Value, phase: &str, log: &mut JsonlLog) {
        if self.delay_ms > 0 {
            std::thread::sleep(Duration::from_millis(self.delay_ms));
        }
        let started = Instant::now();
        let request = json!({ "jsonrpc": "2.0", "method": method, "params": params });
        let line = serde_json::to_string(&request)
            .unwrap_or_else(|error| panic!("encode notification: {error}"));
        writeln!(self.stdin, "{line}")
            .unwrap_or_else(|error| panic!("write notification: {error}"));
        self.stdin
            .flush()
            .unwrap_or_else(|error| panic!("flush notification: {error}"));
        log.event(LogDetails {
            turn: self.turn,
            phase,
            tool: None,
            elapsed_ms: started.elapsed().as_millis(),
            delay_ms: self.delay_ms,
            final_status: None,
            failure_reason: None,
        });
    }

    fn call(&mut self, tool: &str, arguments: Value, phase: &str, log: &mut JsonlLog) -> Value {
        let response = self.request(
            "tools/call",
            json!({ "name": tool, "arguments": arguments }),
            phase,
            Some(tool),
            log,
        );
        assert!(
            response.get("result").is_some(),
            "tools/call transport error: {response}"
        );
        response["result"].clone()
    }
}

// The default fixture is a scoped chapter job. Exercise general chat only
// after explicitly replacing that sidecar with a regular host snapshot.
fn use_chat_snapshot(fixture: &Fixture) {
    let mut snapshot =
        dawnsight_mcp::read_snapshot(&fixture.snapshot_path).expect("read chat fixture");
    snapshot.anchor.as_mut().expect("anchor").max_spoiler_scope = Some("up_to_episode".into());
    dawnsight_mcp::write_snapshot(&fixture.snapshot_path, &snapshot).expect("write chat fixture");
}

fn enable_test_capabilities(fixture: &Fixture) {
    let raw = fs::read_to_string(&fixture.snapshot_path)
        .unwrap_or_else(|error| panic!("read snapshot for capabilities: {error}"));
    let mut snapshot: Value = serde_json::from_str(&raw)
        .unwrap_or_else(|error| panic!("decode snapshot for capabilities: {error}"));
    let capabilities = snapshot
        .get_mut("capabilities")
        .and_then(Value::as_object_mut)
        .unwrap_or_else(|| panic!("snapshot capabilities missing"));
    capabilities.insert("visionCapable".to_owned(), json!(true));
    capabilities.insert("subtitleWorkshopEnabled".to_owned(), json!(true));
    capabilities.insert("videoAnnotationsEnabled".to_owned(), json!(true));
    fs::write(
        &fixture.snapshot_path,
        serde_json::to_string_pretty(&snapshot)
            .unwrap_or_else(|error| panic!("encode capabilities snapshot: {error}")),
    )
    .unwrap_or_else(|error| panic!("write capabilities snapshot: {error}"));
}

impl Drop for McpDriver {
    fn drop(&mut self) {
        let _ = self.stdin.flush();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn text_payload(result: &Value) -> Value {
    let text = result["content"]
        .as_array()
        .and_then(|blocks| blocks.first())
        .and_then(|block| block["text"].as_str())
        .unwrap_or_else(|| panic!("missing MCP text payload: {result}"));
    assert!(
        !text.contains('\n'),
        "MCP JSON text includes formatting lines"
    );
    serde_json::from_str(text).unwrap_or_else(|error| panic!("decode MCP text payload: {error}"))
}

fn is_tool_error(result: &Value) -> bool {
    result["isError"].as_bool() == Some(true)
}

fn assert_jsonl_contract(log: &JsonlLog, expected_status: &str) {
    let content =
        fs::read_to_string(&log.path).unwrap_or_else(|error| panic!("read JSONL: {error}"));
    let events = content
        .lines()
        .map(|line| {
            serde_json::from_str::<Value>(line)
                .unwrap_or_else(|error| panic!("invalid JSONL: {error}"))
        })
        .collect::<Vec<_>>();
    assert!(!events.is_empty());
    assert!(events.iter().all(|event| {
        event.get("phase").is_some()
            && event.get("tool").is_some()
            && event.get("elapsed_ms").is_some()
            && event.get("delay_ms").is_some()
    }));
    let expected_delay = std::env::var(DELAY_ENV)
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(0);
    assert!(events
        .iter()
        .filter(|event| event["phase"] != "server_spawn" && event["final_status"].is_null())
        .all(|event| event["delay_ms"] == expected_delay));
    assert_eq!(
        events
            .last()
            .and_then(|event| event["final_status"].as_str()),
        Some(expected_status)
    );
    let final_event = events
        .last()
        .unwrap_or_else(|| panic!("missing final JSONL event"));
    assert!(final_event["elapsed_ms"]
        .as_u64()
        .is_some_and(|elapsed_ms| elapsed_ms > 0));
}

fn outline(driver: &mut McpDriver, log: &mut JsonlLog) -> Vec<i64> {
    let result = driver.call(
        "dawnsight_create_chapter_outline",
        json!({
            "chapters": [
                { "stableId": "opening", "startMs": 0, "endMs": 4_000, "title": "雨夜开门" },
                { "stableId": "decision", "startMs": 4_000, "endMs": 8_000, "title": "决定调查" }
            ]
        }),
        "outline",
        log,
    );
    assert!(!is_tool_error(&result), "outline failed: {result}");
    text_payload(&result)["chapters"]
        .as_array()
        .unwrap_or_else(|| panic!("outline payload: {result}"))
        .iter()
        .map(|chapter| {
            chapter["chapterId"]
                .as_i64()
                .unwrap_or_else(|| panic!("chapter id: {chapter}"))
        })
        .collect()
}

#[test]
fn chapter_mcp_stdio_happy_path_projects_outline_evidence_draft_and_finalize() {
    let fixture = fixture("happy-path");
    let mut log = JsonlLog::new(
        &fixture.root,
        "happy_path",
        fixture.context.task_id,
        fixture.context.attempt_id,
    );
    let mut driver = McpDriver::spawn_with_profile(&fixture, &mut log, "chapter");
    driver.initialize_and_list(&mut log);

    let transcript = driver.call(
        "dawnsight_get_transcript_window",
        json!({ "beforeSec": 2, "afterSec": 2 }),
        "evidence",
        &mut log,
    );
    assert!(
        !is_tool_error(&transcript),
        "transcript failed: {transcript}"
    );
    assert!(serde_json::to_string(&text_payload(&transcript))
        .unwrap()
        .contains("固定字幕"));

    let chapters = outline(&mut driver, &mut log);
    let duplicate = driver.call(
        "dawnsight_create_chapter_outline",
        json!({
            "chapters": [
                { "stableId": "opening", "startMs": 0, "endMs": 4_000, "title": "雨夜开门" },
                { "stableId": "decision", "startMs": 4_000, "endMs": 8_000, "title": "决定调查" }
            ]
        }),
        "outline_retry",
        &mut log,
    );
    let duplicate_ids = text_payload(&duplicate)["chapters"]
        .as_array()
        .unwrap_or_else(|| panic!("duplicate outline: {duplicate}"))
        .iter()
        .map(|chapter| chapter["chapterId"].as_i64().unwrap_or_default())
        .collect::<Vec<_>>();
    assert_eq!(duplicate_ids, chapters);

    let mut asset_ids = Vec::new();
    for (index, chapter_id) in chapters.iter().enumerate() {
        let timestamp_ms = if index == 0 { 2_000 } else { 6_000 };
        let evidence = driver.call(
            "dawnsight_capture_chapter_evidence",
            json!({ "chapterId": chapter_id, "timestampsMs": [timestamp_ms] }),
            "evidence",
            &mut log,
        );
        assert!(!is_tool_error(&evidence), "evidence failed: {evidence}");
        assert!(evidence["content"]
            .as_array()
            .is_some_and(|blocks| blocks.iter().any(|block| block["type"] == "image")));
        let asset_id = text_payload(&evidence)["assets"][0]["assetId"]
            .as_i64()
            .unwrap_or_else(|| panic!("asset payload: {evidence}"));
        asset_ids.push(asset_id);
        let draft = driver.call(
            "dawnsight_update_chapter_draft",
            json!({
                "chapterId": chapter_id,
                "title": if index == 0 { "雨夜开门" } else { "决定调查" },
                "mainline": if index == 0 { "门在雨夜打开，冲突被引入。" } else { "两人根据线索决定继续调查。" },
                "recap": "固定字幕和固定画面共同构成证据。",
                "outlook": "调查将进入下一段。",
                "highlights": ["固定证据"],
                "questions": ["谁打开了门？"],
                "evidenceAssetIds": [asset_id],
                "draftKey": "blackbox-v1"
            }),
            "draft",
            &mut log,
        );
        assert!(!is_tool_error(&draft), "draft failed: {draft}");
    }

    let finalized = driver.call(
        "dawnsight_finalize_chapter_task",
        json!({}),
        "finalize",
        &mut log,
    );
    assert!(!is_tool_error(&finalized), "finalize failed: {finalized}");
    assert_eq!(text_payload(&finalized)["status"], "published");
    log.final_status(driver.turn, "succeeded", None);
    assert_jsonl_contract(&log, "succeeded");

    let database = Database::open(&fixture.database_path)
        .unwrap_or_else(|error| panic!("reopen database: {}", error.message));
    let repository = database.repository();
    let chapters = repository
        .list_chapters_by_agent_task(fixture.context.task_id, fixture.context.episode_id)
        .unwrap();
    assert_eq!(chapters.len(), 2);
    assert!(chapters
        .iter()
        .all(|chapter| chapter.status == "ready" && chapter.mainline.is_some()));
    assert_eq!(
        repository
            .list_chapter_assets_by_chapter(chapters[0].id)
            .unwrap()
            .len(),
        1
    );
    assert_eq!(
        repository
            .list_chapter_assets_by_chapter(chapters[1].id)
            .unwrap()
            .len(),
        1
    );
    assert!(repository
        .get_agent_task(fixture.context.task_id)
        .unwrap()
        .is_some_and(|task| task.status == "succeeded"));
    assert!(repository
        .list_watch_feed_items_by_episode(fixture.context.episode_id)
        .unwrap()
        .iter()
        .all(|item| item.published_at_ms.is_some()));
    assert_eq!(asset_ids.len(), 2);
}

#[test]
fn chapter_mcp_stdio_records_validation_failure_without_publishing_after_three_invalid_calls() {
    let fixture = fixture("three-failures");
    let mut log = JsonlLog::new(
        &fixture.root,
        "three_failures",
        fixture.context.task_id,
        fixture.context.attempt_id,
    );
    let mut driver = McpDriver::spawn(&fixture, &mut log);
    driver.initialize_and_list(&mut log);
    let chapters = outline(&mut driver, &mut log);
    let chapter_id = chapters[0];
    let mut reasons = Vec::new();
    for retry in 1..=3 {
        let result = driver.call(
            "dawnsight_update_chapter_draft",
            json!({
                "chapterId": chapter_id,
                "mainline": "这次输入故意引用不存在的证据。",
                "evidenceAssetIds": [999_999],
                "draftKey": "blackbox-invalid"
            }),
            "validation_retry",
            &mut log,
        );
        assert!(
            is_tool_error(&result),
            "retry {retry} unexpectedly succeeded: {result}"
        );
        let reason = result["content"][0]["text"]
            .as_str()
            .unwrap_or("unknown")
            .to_owned();
        assert!(!reason.is_empty());
        reasons.push(reason);
    }
    assert_eq!(reasons.len(), 3);
    log.final_status(
        driver.turn,
        "validation_failure",
        Some("not_published: three invalid MCP tool calls"),
    );
    assert_jsonl_contract(&log, "validation_failure");
    let database = Database::open(&fixture.database_path)
        .unwrap_or_else(|error| panic!("reopen database: {}", error.message));
    let repository = database.repository();
    assert!(repository
        .list_chapter_assets_by_chapter(chapter_id)
        .unwrap()
        .is_empty());
    assert!(repository
        .get_latest_chapter_revision(chapter_id)
        .unwrap()
        .is_none());
    let task = repository
        .get_agent_task(fixture.context.task_id)
        .unwrap()
        .unwrap_or_else(|| panic!("chapter task disappeared"));
    assert_eq!(task.status, "running");
    let chapters = repository
        .list_chapters_by_agent_task(fixture.context.task_id, fixture.context.episode_id)
        .unwrap();
    assert!(chapters.iter().all(|chapter| chapter.status == "draft"));
}

#[test]
fn chapter_mcp_stdio_rejects_foreign_scope_and_unauthorized_tool() {
    let fixture = fixture("scope");
    let mut log = JsonlLog::new(
        &fixture.root,
        "scope",
        fixture.context.task_id,
        fixture.context.attempt_id,
    );
    let mut driver = McpDriver::spawn(&fixture, &mut log);
    driver.initialize_and_list(&mut log);
    let chapters = outline(&mut driver, &mut log);
    let foreign = driver.call(
        "dawnsight_update_chapter_draft",
        json!({
            "taskId": 999_999,
            "attemptId": 999_999,
            "episodeId": 999_999,
            "chapterId": fixture.foreign_chapter_id,
            "mainline": "越权章节不应写入。",
            "evidenceAssetIds": [1],
            "draftKey": "scope-attack"
        }),
        "scope_rejection",
        &mut log,
    );
    assert!(
        is_tool_error(&foreign),
        "foreign chapter unexpectedly accepted: {foreign}"
    );
    let unauthorized = driver.call(
        "dawnsight_write_subtitle_track",
        json!({ "lang": "zh-CN", "cues": [] }),
        "scope_rejection",
        &mut log,
    );
    assert!(
        is_tool_error(&unauthorized),
        "unauthorized tool unexpectedly accepted: {unauthorized}"
    );
    log.final_status(
        driver.turn,
        "failed",
        Some("foreign chapter scope or unauthorized tool rejected"),
    );
    assert_jsonl_contract(&log, "failed");
    let database = Database::open(&fixture.database_path)
        .unwrap_or_else(|error| panic!("reopen database: {}", error.message));
    let repository = database.repository();
    assert!(repository
        .list_chapters_by_agent_task(fixture.context.task_id, fixture.context.episode_id)
        .unwrap()[0]
        .mainline
        .is_none());
    assert_eq!(
        repository
            .list_chapter_assets_by_chapter(chapters[0])
            .unwrap()
            .len(),
        0
    );
}

#[test]
fn chapter_catalog_denies_chat_side_effects_even_with_all_flags_enabled() {
    let fixture = fixture("chapter-permissions");
    enable_test_capabilities(&fixture);
    let mut log = JsonlLog::new(
        &fixture.root,
        "chapter_permissions",
        fixture.context.task_id,
        fixture.context.attempt_id,
    );
    let mut driver = McpDriver::spawn_profile_with_video(&fixture, &mut log, "chat", true);
    let discovered = driver.request("server/discover", json!({}), "discover", None, &mut log);
    let listed = driver.initialize_and_list(&mut log);
    let instructions = discovered["result"]["instructions"]
        .as_str()
        .expect("chapter instructions");
    assert!(discovered["result"]["capabilities"]["extensions"].is_null());
    let tools = listed["result"]["tools"].as_array().expect("tools");
    let names: Vec<_> = tools
        .iter()
        .map(|tool| tool["name"].as_str().expect("tool name"))
        .collect();
    assert_eq!(names.len(), 10);
    for name in &names {
        assert!(instructions.contains(name));
    }
    for (name, args) in [
        ("dawnsight_get_display_guide", json!({"kind":"cards"})),
        ("dawnsight_seek_playback", json!({"positionMs": 500})),
        (
            "dawnsight_propose_video_annotation",
            json!({"body":"test","positionMs":500}),
        ),
        (
            "dawnsight_write_subtitle_track",
            json!({"lang":"fr","cues":[{"startMs":0,"endMs":500,"text":"test"}]}),
        ),
        ("dawnsight_get_subtitle_cues", json!({})),
        ("dawnsight_capture_frames", json!({})),
        ("dawnsight_capture_video_clip", json!({"beforeSec":1})),
        ("dawnsight_capture_audio_clip", json!({"beforeSec":1})),
    ] {
        assert!(!names.contains(&name));
        assert!(!instructions.contains(name));
        let denied = driver.call(name, args, "denied", &mut log);
        assert!(is_tool_error(&denied));
        assert_eq!(denied["content"][0]["text"], "该工具未对当前任务开放");
    }
    assert!(!fixture.root.join(".dawnsight/mcp-control.json").exists());
    assert!(
        dawnsight_notes::proposal::load_latest_proposal(&fixture.root)
            .unwrap()
            .is_none()
    );
    assert!(!fixture.root.join("Fixture.Show.S01E01.fr.srt").exists());
    let mut chapter = McpDriver::spawn_profile_with_video(&fixture, &mut log, "chapter", true);
    let explicit = chapter.initialize_and_list(&mut log);
    assert_eq!(explicit["result"]["tools"], listed["result"]["tools"]);
    use_chat_snapshot(&fixture);
    let empty = chapter.initialize(&mut log);
    assert_eq!(empty["result"]["tools"], json!([]));
    for name in [
        "dawnsight_seek_playback",
        "dawnsight_create_chapter_outline",
    ] {
        let denied = chapter.call(name, json!({"positionMs":500}), "missing_scope", &mut log);
        assert_eq!(denied["content"][0]["text"], "该工具未对当前任务开放");
    }
    assert!(!fixture.root.join(".dawnsight/mcp-control.json").exists());
    log.final_status(driver.turn, "completed", None);
    assert_jsonl_contract(&log, "completed");
}

#[test]
fn native_stdio_encodes_silent_video_and_analyzes_real_audio() {
    let fixture = fixture("native-stdio");
    let mut log = JsonlLog::new(
        &fixture.root,
        "native_stdio",
        fixture.context.task_id,
        fixture.context.attempt_id,
    );
    let mut snapshot = dawnsight_mcp::read_snapshot(&fixture.snapshot_path).unwrap();
    snapshot.online = None;
    snapshot.capabilities.as_mut().unwrap().vision_capable = true;
    let anchor = snapshot.anchor.as_mut().unwrap();
    let media = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../dawnsight-player/tests/fixtures/dual-audio.mkv");
    anchor.media_path = media.to_string_lossy().into_owned();
    anchor.position_ms = 3500;
    dawnsight_mcp::write_snapshot(&fixture.snapshot_path, &snapshot).unwrap();

    let mut driver = McpDriver::spawn_with_capture(&fixture, &mut log, "chat", true, false);
    let info = driver.request("server/discover", json!({}), "discover", None, &mut log);
    let tools = driver.request("tools/list", json!({}), "list", None, &mut log);
    let tool = "dawnsight_capture_video_clip";
    assert_eq!(
        info["result"]["capabilities"]["extensions"]["io.github.yitom486/video-clip"]["mimeType"],
        "video/mp4"
    );
    for result in [&info, &tools] {
        assert!(result.to_string().contains(tool));
        assert!(result.to_string().contains("dawnsight_capture_audio_clip"));
        assert!(result.to_string().contains("dawnsight_capture_frames"));
    }
    let video_tool = tools["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["name"] == tool)
        .unwrap();
    assert!(video_tool["description"]
        .as_str()
        .unwrap()
        .contains("silent"));
    assert!(video_tool["inputSchema"]["properties"]
        .get("audioTrackIndex")
        .is_none());
    for args in [
        json!({"startMs":3000,"endMs":3501}),
        json!({"startMs":1000,"endMs":1500,"beforeSec":1}),
        json!({"beforeSec":-1}),
        json!({"afterSec":"invalid"}),
        json!({"beforeSec":21}),
        json!({"beforeSec":1,"afterSec":1}),
        json!({"beforeSec":1,"audioTrackIndex":0}),
        json!({"beforeSec":1,"audioTrackIndex":1}),
    ] {
        let rejected = driver.call(tool, args, "boundary", &mut log);
        assert!(is_tool_error(&rejected));
        assert!(rejected["content"][1].is_null());
    }
    for args in [
        json!({"startMs":1000,"endMs":1500,"atSec":1}),
        json!({"centerMs":1500,"atSec":1}),
        json!({"centerMs":1500,"radiusSec":1,"beforeSec":1}),
        json!({"centerMs":null}),
        json!({"beforeSec":"1"}),
        json!({"beforeSec":-1}),
        json!({"afterSec":2.5}),
        json!({"typoBeforeSec":1}),
    ] {
        for name in [tool, "dawnsight_capture_audio_clip"] {
            let rejected = driver.call(name, args.clone(), "window", &mut log);
            assert!(is_tool_error(&rejected));
            assert!(rejected["content"][1].is_null());
        }
    }
    for args in [
        json!({"beforeSec":61}),
        json!({"radiusSec":31}),
        json!({"audioTrackIndex":null}),
    ] {
        let rejected = driver.call("dawnsight_capture_audio_clip", args, "window", &mut log);
        assert!(is_tool_error(&rejected));
        assert!(rejected["content"][1].is_null());
    }
    // Use the actual VP9 fixture rather than a pre-recorded clip response.
    let mut video_snapshot = snapshot.clone();
    let anchor = video_snapshot.anchor.as_mut().unwrap();
    anchor.media_path = media
        .with_file_name("seek.webm")
        .to_string_lossy()
        .into_owned();
    anchor.position_ms = 1500;
    dawnsight_mcp::write_snapshot(&fixture.snapshot_path, &video_snapshot).unwrap();
    let clip = driver.call(tool, json!({"beforeSec":1}), "video", &mut log);
    assert!(!is_tool_error(&clip), "{}", clip["content"][0]["text"]);
    let resource = &clip["content"][1]["resource"];
    assert_eq!(resource["mimeType"], "video/mp4");
    assert!(resource["uri"].as_str().unwrap().ends_with("/500-1500.mp4"));
    assert!(clip["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("audio: none"));
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    let bytes = STANDARD.decode(resource["blob"].as_str().unwrap()).unwrap();
    assert_eq!(&bytes[4..8], b"ftyp");
    assert!(bytes.windows(4).any(|tag| tag == b"avc1"));
    assert!(bytes.windows(4).any(|tag| tag == b"mdat"));
    assert!(bytes.len() < 6 * 1024 * 1024);
    assert!(!clip.to_string().contains("seek.webm"));
    video_snapshot.capabilities.as_mut().unwrap().vision_capable = false;
    dawnsight_mcp::write_snapshot(&fixture.snapshot_path, &video_snapshot).unwrap();
    let denied = driver.call(tool, json!({"beforeSec":1}), "denied", &mut log);
    assert_eq!(denied["content"][0]["text"], "该工具未对当前任务开放");
    dawnsight_mcp::write_snapshot(&fixture.snapshot_path, &snapshot).unwrap();
    let audio = driver.call(
        "dawnsight_capture_audio_clip",
        json!({"startMs":500,"endMs":1500}),
        "audio",
        &mut log,
    );
    assert_eq!(audio["content"][1]["mimeType"], "audio/wav", "{audio}");
    let marks = driver.call(
        "dawnsight_get_audio_marks",
        json!({"centerMs":1500,"radiusSec":1}),
        "analysis",
        &mut log,
    );
    assert!(!is_tool_error(&marks), "{marks}");
    let payload = text_payload(&marks);
    assert_eq!(payload["centerMs"], 1500);
    assert!(payload["silences"].is_array() && payload["peaks"].is_array());
    snapshot.anchor.as_mut().unwrap().media_path = fixture.context.media_path.clone();
    dawnsight_mcp::write_snapshot(&fixture.snapshot_path, &snapshot).unwrap();
    let error = driver.call(
        "dawnsight_get_audio_marks",
        json!({}),
        "bad_input",
        &mut log,
    );
    assert_eq!(error["content"][0]["text"], "无法分析当前媒体音频");
    log.final_status(driver.turn, "completed", None);
    assert_jsonl_contract(&log, "completed");
}

#[test]
fn in_flight_video_drops_results_after_revocation_or_media_replacement() {
    check_in_flight_capture("revoke-video", "dawnsight_capture_video_clip");
}

#[test]
fn in_flight_audio_marks_drop_results_after_turn_or_media_replacement() {
    check_in_flight_capture("revoke-marks", "dawnsight_get_audio_marks");
}

fn check_in_flight_capture(scenario: &str, tool: &str) {
    let fixture = fixture(scenario);
    let mut log = JsonlLog::new(
        &fixture.root,
        scenario,
        fixture.context.task_id,
        fixture.context.attempt_id,
    );
    let mut snapshot = dawnsight_mcp::read_snapshot(&fixture.snapshot_path).unwrap();
    snapshot.online = None;
    dawnsight_mcp::write_snapshot(&fixture.snapshot_path, &snapshot).unwrap();
    let mut driver = McpDriver::spawn_profile_with_video(&fixture, &mut log, "chat", true);
    let listed = driver.initialize(&mut log);
    assert!(listed.to_string().contains(tool));
    let pause = fixture.capture_dir.join("pause-clip");
    let started = fixture.capture_dir.join("clip-started");
    fs::write(fixture.capture_dir.join("clip.mp4"), b"private video").unwrap();
    for id in ["replace", "revoke"] {
        let analysis = tool == "dawnsight_get_audio_marks";
        if analysis {
            // The pause is after actual decoding, before the final scope check.
            let media = fixture.root.join("analysis.mkv");
            fs::copy(
                Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../dawnsight-player/tests/fixtures/dual-audio.mkv"),
                &media,
            )
            .unwrap();
            let anchor = snapshot.anchor.as_mut().unwrap();
            anchor.media_path = media.to_string_lossy().into_owned();
            anchor.duration_ms = Some(12_000);
            anchor.position_ms = 5_000;
            dawnsight_mcp::write_snapshot(&fixture.snapshot_path, &snapshot).unwrap();
        }
        fs::write(&pause, []).unwrap();
        let request = json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":{
            "_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{}},
            "name":tool,"arguments":{"beforeSec":1}
        }});
        writeln!(driver.stdin, "{request}").unwrap();
        driver.stdin.flush().unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        while !started.is_file() {
            assert!(
                Instant::now() < deadline,
                "capture did not reach the test barrier"
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        if id == "replace" {
            fs::write(&snapshot.anchor.as_ref().unwrap().media_path, b"changed").unwrap();
        } else {
            if analysis {
                snapshot.anchor.as_mut().unwrap().position_ms += 1_000;
            } else {
                snapshot.capabilities.as_mut().unwrap().vision_capable = false;
            }
            dawnsight_mcp::write_snapshot(&fixture.snapshot_path, &snapshot).unwrap();
        }
        fs::remove_file(&started).unwrap();
        fs::remove_file(&pause).unwrap();
        let mut line = String::new();
        driver.stdout.read_line(&mut line).unwrap();
        let reply: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(reply["id"], id);
        assert!(is_tool_error(&reply["result"]));
        assert!(reply["result"]["content"][1].is_null());
        assert!(!line.contains("Fixture.Show"));
        assert!(
            !line.contains("analysis.mkv") && !line.contains("silences") && !line.contains("peaks")
        );
    }
    log.final_status(driver.turn, "completed", None);
    assert_jsonl_contract(&log, "completed");
}

#[test]
fn discovery_instructions_match_the_actual_catalog_and_refresh_with_scope() {
    let fixture = fixture("discovery");
    use_chat_snapshot(&fixture);
    let mut log = JsonlLog::new(
        &fixture.root,
        "discovery",
        fixture.context.task_id,
        fixture.context.attempt_id,
    );
    let mut driver = McpDriver::spawn_profile_with_video(&fixture, &mut log, "chat", true);
    let mut snapshot = dawnsight_mcp::read_snapshot(&fixture.snapshot_path).expect("snapshot");
    for (local, vision) in [(false, true), (true, true), (true, false)] {
        if local {
            snapshot.online = None;
        }
        snapshot.capabilities.as_mut().unwrap().vision_capable = vision;
        dawnsight_mcp::write_snapshot(&fixture.snapshot_path, &snapshot).unwrap();
        let info = driver.request("server/discover", json!({}), "discover", None, &mut log);
        let catalog = driver.request("tools/list", json!({}), "list", None, &mut log);
        let names: Vec<_> = catalog["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v["name"].as_str().unwrap())
            .collect();
        let text = info["result"]["instructions"].as_str().unwrap();
        assert_eq!(
            info["result"]["capabilities"]["extensions"]["io.github.yitom486/video-clip"]
                ["mimeType"]
                == "video/mp4",
            local && vision
        );
        for name in dawnsight_core::tool_contract::ALL_TOOLS {
            assert_eq!(text.contains(name), names.contains(name), "{name}");
        }
        assert_eq!(
            names.contains(&"dawnsight_capture_video_clip"),
            local && vision
        );
        assert_eq!(names.contains(&"dawnsight_capture_audio_clip"), local);
        assert_eq!(names.contains(&"dawnsight_capture_frames"), vision);
        assert_eq!(text.contains("timestampsMs"), vision);
        assert!(text.chars().count() < 4000);
    }
    let mut legacy = McpDriver::spawn_profile_with_video(&fixture, &mut log, "chat", true);
    legacy.modern = false;
    let old = legacy.request("initialize",json!({"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"fixture","version":"1"}}),"initialize",None,&mut log);
    legacy.notify(
        "notifications/initialized",
        json!({}),
        "initialized",
        &mut log,
    );
    let text = old["result"]["instructions"].as_str().unwrap();
    assert!(text.contains("dawnsight_capture_audio_clip"));
    assert!(!text.contains("dawnsight_capture_frames"));
    assert!(!text.contains("dawnsight_capture_video_clip"));
    let old_list = legacy.request("tools/list", json!({}), "list", None, &mut log);
    assert!(!old_list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .any(|t| t["name"] == "dawnsight_capture_video_clip"));
    assert!(is_tool_error(&legacy.call(
        "dawnsight_capture_video_clip",
        json!({"beforeSec":1}),
        "denied",
        &mut log
    )));
    log.final_status(legacy.turn, "completed", None);
    assert_jsonl_contract(&log, "completed");
}

#[test]
fn mcp_stdio_blackbox_exercises_non_chapter_tool_matrix() {
    let fixture = fixture("core-tools");
    use_chat_snapshot(&fixture);
    enable_test_capabilities(&fixture);

    let mut chat_log = JsonlLog::new(
        &fixture.root,
        "core_tools_chat",
        fixture.context.task_id,
        fixture.context.attempt_id,
    );
    let mut chat = McpDriver::spawn(&fixture, &mut chat_log);
    let listed = chat.initialize(&mut chat_log);
    let listed_names: Vec<&str> = listed["result"]["tools"]
        .as_array()
        .unwrap_or_else(|| panic!("chat tools/list payload: {listed}"))
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    for expected in [
        "dawnsight_get_playback_context",
        "dawnsight_get_transcript_window",
        "dawnsight_search_transcript",
        "dawnsight_collect_chapter_evidence",
        "dawnsight_capture_frames",
        "dawnsight_propose_video_annotation",
        "dawnsight_seek_playback",
    ] {
        assert!(
            listed_names.contains(&expected),
            "chat tools/list omitted {expected}: {listed_names:?}"
        );
    }

    let playback = chat.call(
        "dawnsight_get_playback_context",
        json!({}),
        "playback_context",
        &mut chat_log,
    );
    assert!(
        !is_tool_error(&playback),
        "playback context failed: {playback}"
    );
    assert_eq!(
        text_payload(&playback)["anchor"]["positionMs"],
        json!(2_000)
    );

    let transcript = chat.call(
        "dawnsight_get_transcript_window",
        json!({ "centerMs": 2_000, "radiusSec": 1 }),
        "transcript_window",
        &mut chat_log,
    );
    assert!(
        !is_tool_error(&transcript),
        "transcript window failed: {transcript}"
    );
    let transcript_payload = text_payload(&transcript);
    assert_eq!(transcript_payload["centerMs"], json!(2_000));
    assert!(transcript_payload["lines"]
        .as_array()
        .is_some_and(|lines| lines
            .iter()
            .any(|line| { line["text"] == "固定字幕：两人决定继续调查。" })));

    let search = chat.call(
        "dawnsight_search_transcript",
        json!({ "query": "固定字幕", "limit": 1 }),
        "transcript_search",
        &mut chat_log,
    );
    let search = text_payload(&search);
    assert_eq!(search["totalMatches"], 2);
    assert_eq!(search["matches"][0]["hit"]["startMs"], 500);
    assert_eq!(search["matches"][0]["after"][0]["ref"], "[00:02]");
    assert_eq!(search["nextOffset"], 1);

    let evidence = chat.call(
        "dawnsight_collect_chapter_evidence",
        json!({ "throughMs": 2_500 }),
        "collect_chapter_evidence",
        &mut chat_log,
    );
    let evidence = text_payload(&evidence);
    assert_eq!(evidence["chapter"]["title"], "开场");
    assert_eq!(evidence["subtitleStatus"], "available");
    assert_eq!(evidence["totalCues"], 1);
    assert_eq!(evidence["evidence"][0]["text"], "固定字幕：门在雨夜打开。");
    assert!(evidence["frameCandidateMs"].is_null());
    assert!(!evidence.to_string().contains("继续调查")); // cue straddles the cutoff
    assert!(!evidence.to_string().contains("fixture.srt")); // no path metadata
    let paged = chat.call(
        "dawnsight_collect_chapter_evidence",
        json!({ "chapterId": 1, "offset": 1, "limit": 1 }),
        "collect_chapter_evidence_next_page",
        &mut chat_log,
    );
    let paged = text_payload(&paged);
    assert_eq!(paged["totalCues"], 2);
    assert_eq!(paged["evidence"][0]["startMs"], 2_000);
    assert!(paged["nextOffset"].is_null());

    let frames = chat.call(
        "dawnsight_capture_frames",
        json!({ "centerMs": 2_000 }),
        "capture_frames",
        &mut chat_log,
    );
    assert!(!is_tool_error(&frames), "capture frames failed: {frames}");
    let frame_blocks = frames["content"]
        .as_array()
        .unwrap_or_else(|| panic!("capture frame content missing: {frames}"));
    assert!(frame_blocks.iter().any(|block| {
        block["type"] == "image"
            && block["mimeType"] == "image/jpeg"
            && block["data"]
                .as_str()
                .is_some_and(|data| data.starts_with("/9j/"))
    }));

    let annotation = chat.call(
        "dawnsight_propose_video_annotation",
        json!({ "body": "两人决定继续调查。", "positionMs": 2_000 }),
        "annotation_proposal",
        &mut chat_log,
    );
    assert!(
        !is_tool_error(&annotation),
        "annotation proposal failed: {annotation}"
    );
    assert_eq!(
        text_payload(&annotation)["status"],
        json!("pending_confirmation")
    );

    let control_path = fixture.root.join(".dawnsight").join("mcp-control.json");
    let result_path = fixture
        .root
        .join(".dawnsight")
        .join("mcp-control-result.json");
    let host = std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if let Ok(raw) = fs::read_to_string(&control_path) {
                let request: Value = serde_json::from_str(&raw)
                    .unwrap_or_else(|error| panic!("decode seek control: {error}"));
                let response = json!({
                    "nonce": request["nonce"],
                    "status": "ok",
                    "landedPositionMs": request["positionMs"],
                });
                fs::write(
                    &result_path,
                    serde_json::to_string(&response)
                        .unwrap_or_else(|error| panic!("encode seek result: {error}")),
                )
                .unwrap_or_else(|error| panic!("write seek result: {error}"));
                return;
            }
            assert!(
                Instant::now() < deadline,
                "seek control request not observed"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    });
    let seek = chat.call(
        "dawnsight_seek_playback",
        json!({ "positionMs": 7_000, "reason": "blackbox test" }),
        "seek_playback",
        &mut chat_log,
    );
    host.join()
        .unwrap_or_else(|_| panic!("seek host thread failed"));
    assert!(!is_tool_error(&seek), "seek failed: {seek}");
    assert_eq!(text_payload(&seek)["landedPositionMs"], json!(7_000));

    let library = chat.call(
        "dawnsight_get_library_context",
        json!({}),
        "library_context",
        &mut chat_log,
    );
    assert!(
        !is_tool_error(&library),
        "library context failed: {library}"
    );
    assert_eq!(
        text_payload(&library)["series"]["title"],
        json!("Fixture series")
    );

    let episode_index = chat.call(
        "dawnsight_get_episode_index",
        json!({}),
        "episode_index",
        &mut chat_log,
    );
    assert!(
        !is_tool_error(&episode_index),
        "episode index failed: {episode_index}"
    );
    assert_eq!(
        text_payload(&episode_index)["episodes"]
            .as_array()
            .map(Vec::len),
        Some(1)
    );
    assert_eq!(text_payload(&episode_index)["episodes"][0]["episode"], 1);

    let local_choice = format!(
        "sidecar:{}",
        fixture
            .root
            .join("Fixture.Show.S01E01.srt")
            .to_string_lossy()
    );
    let episode_transcript = chat.call(
        "dawnsight_get_episode_transcript",
        json!({
            "season": 1,
            "episode": 1,
            "subtitleChoiceId": local_choice,
            "centerMs": 2_000,
            "radiusSec": 1
        }),
        "episode_transcript",
        &mut chat_log,
    );
    assert!(
        !is_tool_error(&episode_transcript),
        "episode transcript failed: {episode_transcript}"
    );
    assert_eq!(text_payload(&episode_transcript)["season"], json!(1));
    assert!(text_payload(&episode_transcript)["lines"]
        .as_array()
        .is_some_and(|lines| lines
            .iter()
            .any(|line| line["text"] == "固定字幕：固定角色决定继续调查。")));

    let entity_timeline = chat.call(
        "dawnsight_get_entity_timeline",
        json!({
            "names": ["固定角色"],
            "subtitleChoiceId": format!(
                "sidecar:{}",
                fixture
                    .root
                    .join("Fixture.Show.S01E01.srt")
                    .to_string_lossy()
            )
        }),
        "entity_timeline",
        &mut chat_log,
    );
    assert!(
        !is_tool_error(&entity_timeline),
        "entity timeline failed: {entity_timeline}"
    );
    let entity_payload = text_payload(&entity_timeline);
    assert_eq!(entity_payload["derived"], json!(true));
    assert_eq!(entity_payload["spoilerScope"], json!("up_to_anchor"));
    // Default scope enforces spoiler safety: only S01E01 up to anchor is scanned;
    // future S01E02 is excluded instead of leaked.
    assert_eq!(entity_payload["entities"][0]["episodeCount"], json!(1));
    assert_eq!(
        entity_payload["skippedEpisodes"].as_array().map(Vec::len),
        Some(0)
    );

    // Model requesting full_series without host maxSpoilerScope authorization is clamped
    // back to up_to_anchor so it cannot self-escalate past the spoiler boundary.
    let entity_timeline_clamped = chat.call(
        "dawnsight_get_entity_timeline",
        json!({
            "names": ["固定角色"],
            "scope": "full_series",
            "subtitleChoiceId": format!(
                "sidecar:{}",
                fixture
                    .root
                    .join("Fixture.Show.S01E01.srt")
                    .to_string_lossy()
            )
        }),
        "entity_timeline_clamped",
        &mut chat_log,
    );
    assert!(
        !is_tool_error(&entity_timeline_clamped),
        "entity timeline clamped failed: {entity_timeline_clamped}"
    );
    // The chat host explicitly caps this fixture at the episode, so requesting
    // full_series is clamped to up_to_episode and S01E02 is still excluded.
    let entity_clamped_payload = text_payload(&entity_timeline_clamped);
    assert_eq!(
        entity_clamped_payload["spoilerScope"],
        json!("up_to_episode")
    );
    assert_eq!(
        entity_clamped_payload["maxAllowedScope"],
        json!("up_to_episode")
    );
    assert_eq!(entity_clamped_payload["scopeClamped"], json!(true));
    assert_eq!(
        entity_clamped_payload["entities"][0]["episodeCount"],
        json!(1)
    );

    for (tool, arguments) in [
        (
            "dawnsight_get_episode_transcript",
            json!({ "season": 0, "episode": 1 }),
        ),
        ("dawnsight_get_audio_marks", json!({ "radiusSec": 1 })),
        ("dawnsight_get_entity_timeline", json!({ "names": [] })),
        ("dawnsight_search_transcript", json!({ "query": "   " })),
        (
            "dawnsight_collect_chapter_evidence",
            json!({ "chapterId": 1, "startMs": 0, "endMs": 2_000 }),
        ),
    ] {
        let result = chat.call(tool, arguments, "bounded_business_error", &mut chat_log);
        assert!(
            is_tool_error(&result),
            "{tool} unexpectedly succeeded for invalid fixture input: {result}"
        );
        let message = result["content"][0]["text"].as_str().unwrap_or("");
        assert!(
            !message.is_empty(),
            "{tool} returned an empty business error"
        );
        assert!(!message.contains("serde"));
        assert!(!message.contains("stack backtrace"));
    }
    let mut full = dawnsight_mcp::read_snapshot(&fixture.snapshot_path).unwrap();
    full.anchor.as_mut().unwrap().max_spoiler_scope = Some("full_series".into());
    dawnsight_mcp::write_snapshot(&fixture.snapshot_path, &full).unwrap();
    let full_index = text_payload(&chat.call(
        "dawnsight_get_episode_index",
        json!({}),
        "full_index",
        &mut chat_log,
    ));
    assert_eq!(full_index["episodes"].as_array().map(Vec::len), Some(2));
    assert_eq!(full_index["episodes"][1]["episode"], 2);
    chat_log.final_status(chat.turn, "completed", None);
    assert_jsonl_contract(&chat_log, "completed");
    drop(chat);

    let mut subtitle_log = JsonlLog::new(
        &fixture.root,
        "core_tools_subtitle",
        fixture.context.task_id,
        fixture.context.attempt_id,
    );
    let mut workshop =
        McpDriver::spawn_with_profile(&fixture, &mut subtitle_log, "subtitle-workshop");
    let workshop_list = workshop.initialize(&mut subtitle_log);
    let workshop_names: Vec<&str> = workshop_list["result"]["tools"]
        .as_array()
        .unwrap_or_else(|| panic!("subtitle tools/list payload: {workshop_list}"))
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    assert_eq!(
        workshop_names,
        vec![
            "dawnsight_get_subtitle_cues",
            "dawnsight_write_subtitle_track"
        ]
    );

    let cues = workshop.call(
        "dawnsight_get_subtitle_cues",
        json!({ "limit": 1 }),
        "subtitle_cues",
        &mut subtitle_log,
    );
    assert!(!is_tool_error(&cues), "subtitle cues failed: {cues}");
    let cues_payload = text_payload(&cues);
    assert_eq!(cues_payload["total"], json!(2));
    assert_eq!(cues_payload["cues"].as_array().map(Vec::len), Some(1));
    assert_eq!(cues_payload["hasMore"], json!(true));

    let written = workshop.call(
        "dawnsight_write_subtitle_track",
        json!({
            "lang": "en",
            "cues": [{ "startMs": 500, "endMs": 1_500, "text": "The door opens." }]
        }),
        "subtitle_write",
        &mut subtitle_log,
    );
    assert!(!is_tool_error(&written), "subtitle write failed: {written}");
    let written_payload = text_payload(&written);
    let written_path = PathBuf::from(
        written_payload["path"]
            .as_str()
            .unwrap_or_else(|| panic!("subtitle path missing: {written}")),
    );
    assert!(written_path.is_file(), "subtitle sidecar was not written");
    assert!(fs::read_to_string(written_path)
        .unwrap_or_else(|error| panic!("read subtitle sidecar: {error}"))
        .contains("The door opens."));

    for (tool, arguments) in [
        (
            "dawnsight_search_transcript",
            json!({ "query": "固定字幕" }),
        ),
        (
            "dawnsight_collect_chapter_evidence",
            json!({ "chapterId": 1 }),
        ),
    ] {
        let denied = workshop.call(
            tool,
            arguments,
            "unauthorized_profile_tool",
            &mut subtitle_log,
        );
        assert!(
            is_tool_error(&denied),
            "{tool} unexpectedly succeeded under subtitle-workshop profile: {denied}"
        );
        let message = denied["content"][0]["text"].as_str().unwrap_or("");
        assert!(
            !message.is_empty(),
            "{tool} returned an empty unauthorized error"
        );
        assert!(!message.contains("serde"));
        assert!(!message.contains("stack backtrace"));
    }

    subtitle_log.final_status(workshop.turn, "completed", None);
    assert_jsonl_contract(&subtitle_log, "completed");
}

#[test]
fn tool_json_preserves_verbatim_text_and_library_scope_on_both_protocols() {
    let f = fixture("compact-text");
    let mut snapshot = dawnsight_mcp::read_snapshot(&f.snapshot_path).unwrap();
    let quote = "她说：\"别  动。\"\n\t门上写着 A\\B。🎬";
    let transcript = snapshot
        .online
        .as_mut()
        .unwrap()
        .transcript
        .as_mut()
        .unwrap();
    transcript.cues.truncate(1);
    transcript.cues[0].text = quote.into();
    let expected = json!({
        "anchorMs": 2000, "centerMs": 2000, "beforeSec": 3, "afterSec": 3,
        "lines": [{"startMs": 500, "text": quote}]
    });
    let window = "dawnsight_get_transcript_window";
    let library = "dawnsight_get_library_context";
    for modern in [true, false] {
        let scenario = if modern {
            "compact_modern"
        } else {
            "compact_legacy"
        };
        let mut log = JsonlLog::new(&f.root, scenario, f.context.task_id, f.context.attempt_id);
        snapshot.library = None;
        dawnsight_mcp::write_snapshot(&f.snapshot_path, &snapshot).unwrap();
        let mut driver = McpDriver::spawn(&f, &mut log);
        driver.modern = modern;
        let catalog = driver.initialize(&mut log);
        for name in [window, library] {
            assert!(catalog["result"]["tools"]
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t["name"] == name));
        }
        let reply = driver.call(window, json!({}), "verbatim", &mut log);
        assert_eq!(reply["isError"], false);
        assert_eq!(reply["content"][0]["type"], "text");
        assert_eq!(text_payload(&reply), expected);
        // Object key order can differ for typed structs and serde_json::Value.
        assert_eq!(
            reply["content"][0]["text"].as_str().unwrap().len(),
            expected.to_string().len()
        );

        let cold = text_payload(&driver.call(library, json!({}), "cold", &mut log));
        assert_eq!(cold["seriesFromCache"], false);
        assert_eq!(cold["series"]["title"], "Fixture series");
        assert_eq!(cold["episode"]["episode"], 1);
        let mut cached = cold["series"].clone();
        cached["title"] = json!("已缓存的剧名");
        snapshot.library = Some(serde_json::from_value(cached.clone()).unwrap());
        dawnsight_mcp::write_snapshot(&f.snapshot_path, &snapshot).unwrap();
        let warm = text_payload(&driver.call(library, json!({}), "warm", &mut log));
        assert_eq!(warm["seriesFromCache"], true);
        assert_eq!(warm["series"], cached);
        assert_eq!(warm["episode"], cold["episode"]);
        assert_eq!(warm["merged"], cold["merged"]);
        log.final_status(driver.turn, "completed", None);
        assert_jsonl_contract(&log, "completed");
        assert!(!fs::read_to_string(&log.path).unwrap().contains("门上写着"));
    }
}

#[test]
fn modern_requests_validate_metadata_without_discovery_and_preserve_legacy_access() {
    let fixture = fixture("protocol");
    let mut log = JsonlLog::new(
        &fixture.root,
        "protocol",
        fixture.context.task_id,
        fixture.context.attempt_id,
    );
    let mut driver = McpDriver::spawn(&fixture, &mut log);
    let list = driver.request("tools/list", json!({}), "direct_list", None, &mut log);
    assert!(list["result"]["tools"].is_array());
    let unsupported = driver.request("tools/call", json!({
        "_meta": {"io.modelcontextprotocol/protocolVersion": "2099-01-01", "io.modelcontextprotocol/clientCapabilities": {}},
        "name":"dawnsight_seek_playback","arguments":{"positionMs":1000}
    }), "unsupported", None, &mut log);
    assert_eq!(unsupported["error"]["code"], -32022);
    assert_eq!(unsupported["error"]["data"]["supported"][0], "2026-07-28");
    assert!(!fixture.root.join(".dawnsight/mcp-control.json").exists());
    let missing = driver.request(
        "ping",
        json!({"_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28"}}),
        "invalid",
        None,
        &mut log,
    );
    assert_eq!(missing["error"]["code"], -32602);
    let mut legacy = McpDriver::spawn(&fixture, &mut log);
    legacy.modern = false;
    let old_list = legacy.initialize(&mut log);
    assert_eq!(old_list["result"]["tools"], list["result"]["tools"]);
    let result = legacy.call(
        "dawnsight_get_playback_context",
        json!({}),
        "playback",
        &mut log,
    );
    assert!(!is_tool_error(&result));
    assert!(result.get("resultType").is_none());
    log.final_status(driver.turn, "completed", None);
    assert_jsonl_contract(&log, "completed");
}

#[test]
fn video_window_prefers_negotiated_mp4_and_falls_back_to_frames() {
    let fixture = fixture("video-window");
    use_chat_snapshot(&fixture);
    let mut log = JsonlLog::new(
        &fixture.root,
        "video_window",
        fixture.context.task_id,
        fixture.context.attempt_id,
    );
    let mut chat = McpDriver::spawn_profile_with_video(&fixture, &mut log, "chat", true);
    let mut snapshot = dawnsight_mcp::read_snapshot(&fixture.snapshot_path).expect("snapshot");
    snapshot.online = None;
    let clip_path = fixture.capture_dir.join("clip.mp4");
    fs::write(&clip_path, b"fixture clip").expect("clip fixture");
    let capture = |driver: &mut McpDriver, log: &mut JsonlLog, args: Value| {
        driver.request(
            "tools/call",
            json!({
                "_meta": {
                    "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                    "io.modelcontextprotocol/clientCapabilities": {
                        "extensions":{"io.github.yitom486/video-clip":{"mimeType":"video/mp4"}}
                    }
                },
                "name": "dawnsight_capture_frames", "arguments":args
            }),
            "capture",
            Some("dawnsight_capture_frames"),
            log,
        )["result"]
            .clone()
    };
    let window = json!({"beforeSec":2});
    let has_image = |result: &Value| result["content"][1]["type"] == "image";
    assert!(has_image(&capture(&mut chat, &mut log, window.clone())));
    dawnsight_mcp::write_snapshot(&fixture.snapshot_path, &snapshot).expect("chat snapshot");
    let catalog = |driver: &mut McpDriver, log: &mut JsonlLog, extensions: Value| {
        let res = driver.request(
            "tools/list",
            json!({"_meta":{
                "io.modelcontextprotocol/protocolVersion":"2026-07-28",
                "io.modelcontextprotocol/clientCapabilities":{"extensions": extensions}
            }}),
            "list",
            None,
            log,
        );
        let description = res["result"]["tools"]
            .as_array()
            .expect("catalog")
            .iter()
            .find(|item| item["name"] == "dawnsight_capture_frames")
            .expect("capture")["description"]
            .as_str()
            .expect("description");
        assert!(description.contains("timestampsMs"));
        description.contains("video/mp4")
    };
    let mp4 = json!({"io.github.yitom486/video-clip":{"mimeType":"video/mp4"}});
    assert!(catalog(&mut chat, &mut log, mp4.clone()));
    assert!(!catalog(&mut chat, &mut log, json!({})));
    assert!(has_image(&capture(
        &mut chat,
        &mut log,
        json!({"beforeSec":2,"quality":"high"})
    )));
    let clip = capture(&mut chat, &mut log, window.clone());
    assert_eq!(clip["content"][1]["resource"]["mimeType"], "video/mp4");
    assert_eq!(clip["content"][1]["resource"]["blob"], "Zml4dHVyZSBjbGlw");
    assert!(!clip.to_string().contains("Fixture.Show"));
    assert!(has_image(&chat.call(
        "dawnsight_capture_frames",
        window.clone(),
        "frames",
        &mut log
    )));
    assert!(has_image(&capture(&mut chat, &mut log, json!({}))));
    assert!(has_image(&capture(
        &mut chat,
        &mut log,
        json!({"afterSec":2})
    )));
    let mut denied =
        McpDriver::spawn_profile_with_video(&fixture, &mut log, "subtitle-workshop", true);
    assert!(is_tool_error(&capture(
        &mut denied,
        &mut log,
        window.clone()
    )));
    let mut opt_out = McpDriver::spawn(&fixture, &mut log);
    assert!(!catalog(&mut opt_out, &mut log, mp4));
    assert!(has_image(&capture(&mut opt_out, &mut log, window.clone())));
    fs::remove_file(clip_path).expect("simulate encoder failure");
    assert!(has_image(&capture(&mut chat, &mut log, window)));
    log.final_status(chat.turn, "completed", None);
    assert_jsonl_contract(&log, "completed");
}

#[test]
fn cancelled_chapter_capture_leaves_no_files_or_database_assets() {
    let fixture = fixture("cancel-chapter-capture");
    let mut log = JsonlLog::new(
        &fixture.root,
        "cancel_chapter_capture",
        fixture.context.task_id,
        fixture.context.attempt_id,
    );
    let mut driver = McpDriver::spawn_with_profile(&fixture, &mut log, "chapter");
    driver.initialize_and_list(&mut log);
    let chapter_id = outline(&mut driver, &mut log)[0];
    let name = "dawnsight_capture_chapter_evidence";
    let args = json!({"chapterId":chapter_id, "timestampsMs":[1000, 2000]});
    // Give the second frame distinct content (JPEG comment before the JFIF
    // segment). Otherwise the fixture falls back to a single identical JPEG.
    let mut second = FRAME_JPEG.to_vec();
    second.splice(2..2, [0xff, 0xfe, 0, 3, b'2']);
    fs::write(fixture.capture_dir.join("frame-01.jpg"), second).unwrap();
    let pause = fixture.capture_dir.join("pause-capture");
    fs::write(&pause, []).unwrap();
    let capture = json!({"jsonrpc":"2.0","id":"capture","method":"tools/call","params":{
        "_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{}},
        "name":name,"arguments":args
    }});
    writeln!(driver.stdin, "{capture}").unwrap();
    driver.stdin.flush().unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while !fixture.capture_dir.join("capture-started").is_file() {
        assert!(Instant::now() < deadline, "capture did not start");
        std::thread::sleep(Duration::from_millis(10));
    }
    let dir = fixture
        .database_path
        .parent()
        .unwrap()
        .join("chapter-assets")
        .join(format!("task-{}", fixture.context.task_id))
        .join(format!("chapter-{chapter_id}"));
    assert!(dir
        .read_dir()
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path()
        .join("frame-00.jpg")
        .is_file());
    driver.notify(
        "notifications/cancelled",
        json!({"requestId":"capture"}),
        "cancel",
        &mut log,
    );
    // This read cannot complete until the exclusive capture has returned.
    let context = driver.call(
        "dawnsight_get_playback_context",
        json!({}),
        "context",
        &mut log,
    );
    assert!(!is_tool_error(&context));
    assert!(dir.read_dir().unwrap().next().is_none());
    let count = || {
        Database::open(&fixture.database_path)
            .unwrap()
            .repository()
            .list_chapter_assets_by_chapter(chapter_id)
            .unwrap()
            .len()
    };
    assert_eq!(count(), 0);
    fs::remove_file(pause).unwrap();
    let retry = driver.call(name, args.clone(), "retry", &mut log);
    assert!(!is_tool_error(&retry), "{retry}");
    assert_eq!(count(), 2);
    let repeated = driver.call(name, args, "repeat", &mut log);
    assert!(!is_tool_error(&repeated), "{repeated}");
    assert_eq!(
        text_payload(&retry)["assets"],
        text_payload(&repeated)["assets"]
    );
    assert_eq!(count(), 2);
    let retained = dir
        .read_dir()
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert_eq!(retained.len(), 1);
    assert_eq!(retained[0].path().read_dir().unwrap().count(), 2);
    log.final_status(driver.turn, "completed", None);
    assert_jsonl_contract(&log, "completed");
}

fn wait_for_seek(control: &Path) -> Value {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if let Ok(raw) = fs::read(control) {
            if let Ok(value) = serde_json::from_slice::<Value>(&raw) {
                assert_eq!(value["kind"], "seek");
                assert!(value["nonce"].as_str().is_some_and(|s| !s.is_empty()));
                return value;
            }
        }
        assert!(Instant::now() < deadline, "seek did not start");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn publish_seek_reply(dir: &Path, response: Value) {
    let staging = dir.join("reply.tmp");
    fs::write(&staging, response.to_string()).expect("stage reply");
    fs::rename(staging, dir.join("mcp-control-result.json")).expect("publish reply");
}

#[test]
fn seek_rejects_invalid_inputs_and_does_not_forward_untrusted_host_errors() {
    let f = fixture("seek-errors");
    use_chat_snapshot(&f);
    let mut log = JsonlLog::new(
        &f.root,
        "seek_errors",
        f.context.task_id,
        f.context.attempt_id,
    );
    let mut driver = McpDriver::spawn(&f, &mut log);
    driver.modern = false;
    let name = "dawnsight_seek_playback";
    let catalog = driver.initialize(&mut log);
    assert!(catalog["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .any(|tool| tool["name"] == name && tool["annotations"]["readOnlyHint"] == false));
    let dir = f.root.join(".dawnsight");
    let control = dir.join("mcp-control.json");
    for args in [json!({}), json!({"positionMs": -1})] {
        assert!(is_tool_error(&driver.call(
            name,
            args,
            "invalid_seek",
            &mut log
        )));
        assert!(!control.exists());
    }
    let host = std::thread::spawn(move || {
        let request = wait_for_seek(&control);
        assert_eq!(request["positionMs"], 1500);
        publish_seek_reply(
            &dir,
            json!({
                "nonce":request["nonce"], "status":"error",
                "message":"stderr: /private/untrusted.mp4", "details":"serde diagnostics"
            }),
        );
    });
    let failure = driver.call(name, json!({"positionMs":1500}), "failed_seek", &mut log);
    host.join().unwrap();
    assert!(is_tool_error(&failure));
    assert_eq!(failure["content"][0]["text"], "播放器未能完成跳转");
    log.final_status(driver.turn, "completed", None);
    assert_jsonl_contract(&log, "completed");
    let response = failure.to_string();
    let events = fs::read_to_string(&log.path).expect("read seek events");
    for marker in ["stderr", "untrusted.mp4", "serde diagnostics"] {
        assert!(!response.contains(marker));
        assert!(!events.contains(marker));
    }
}

#[test]
fn cancelled_call_cannot_emit_a_late_response() {
    let fixture = fixture("cancel");
    use_chat_snapshot(&fixture);
    let mut log = JsonlLog::new(
        &fixture.root,
        "cancel",
        fixture.context.task_id,
        fixture.context.attempt_id,
    );
    let mut driver = McpDriver::spawn(&fixture, &mut log);
    let meta = json!({
        "io.modelcontextprotocol/protocolVersion": "2026-07-28",
        "io.modelcontextprotocol/clientCapabilities": {}
    });
    let seek = json!({"jsonrpc":"2.0","id":"seek","method":"tools/call",
        "params":{"_meta":meta,"name":"dawnsight_seek_playback","arguments":{"positionMs":1000}}});
    writeln!(driver.stdin, "{seek}").expect("seek");
    let dir = fixture.root.join(".dawnsight");
    let control = dir.join("mcp-control.json");
    let request = wait_for_seek(&control);
    assert_eq!(request["positionMs"], 1000);
    let cancel =
        json!({"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":"seek"}});
    writeln!(driver.stdin, "{cancel}").expect("cancel");
    let pong = driver.request("ping", json!({}), "ping", None, &mut log);
    assert_eq!(pong["result"]["resultType"], "complete");
    fs::write(
        dir.join("mcp-control-result.json"),
        json!({
            "nonce":request["nonce"],"status":"ok","landedPositionMs":1000
        })
        .to_string(),
    )
    .expect("confirm seek");
    // The read waits for the exclusive seek guard and must be the next reply.
    let context = driver.call(
        "dawnsight_get_playback_context",
        json!({}),
        "context",
        &mut log,
    );
    assert!(!is_tool_error(&context));
    assert!(!control.exists(), "cancelled seek left a live control file");

    // Keep the late success in place until the next seek has published a
    // different nonce. The old receipt must not satisfy the new request.
    let host = std::thread::spawn(move || {
        let next = wait_for_seek(&control);
        assert_ne!(next["nonce"], request["nonce"]);
        assert_eq!(next["positionMs"], 2600);
        publish_seek_reply(
            &dir,
            json!({
                "nonce":next["nonce"], "status":"ok", "landedPositionMs":2590
            }),
        );
    });
    let recovered = driver.call(
        "dawnsight_seek_playback",
        json!({"positionMs":2600}),
        "seek_after_cancel",
        &mut log,
    );
    host.join().unwrap();
    assert!(!is_tool_error(&recovered));
    let payload = text_payload(&recovered);
    assert_eq!(payload["requestedPositionMs"], 2600);
    assert_eq!(payload["landedPositionMs"], 2590);
    log.final_status(driver.turn, "completed", None);
    assert_jsonl_contract(&log, "completed");
}

#[test]
fn native_video_and_audio_clip_tools_enforce_consent_bounds_and_policy() {
    let fixture = fixture("av-clips");
    let mut log = JsonlLog::new(
        &fixture.root,
        "av_clips",
        fixture.context.task_id,
        fixture.context.attempt_id,
    );
    let mut snapshot = dawnsight_mcp::read_snapshot(&fixture.snapshot_path).expect("snapshot");
    snapshot.online = None;
    if let Some(anchor) = snapshot.anchor.as_mut() {
        anchor.position_ms = 6_000;
    }
    dawnsight_mcp::write_snapshot(&fixture.snapshot_path, &snapshot).expect("local chat snapshot");

    fs::write(fixture.capture_dir.join("clip.mp4"), b"fixture-mp4-data").expect("mp4 fixture");
    fs::write(fixture.capture_dir.join("clip.wav"), b"RIFFfixture-wav").expect("wav fixture");

    let list_names = |driver: &mut McpDriver, log: &mut JsonlLog| -> Vec<String> {
        let res = driver.request("tools/list", json!({}), "list", None, log);
        res["result"]["tools"]
            .as_array()
            .expect("tools array")
            .iter()
            .filter_map(|item| item["name"].as_str().map(str::to_owned))
            .collect()
    };

    // 1. Authorized local Chat session exposes both tools in tools/list.
    let mut chat = McpDriver::spawn_profile_with_video(&fixture, &mut log, "chat", true);
    let names = list_names(&mut chat, &mut log);
    assert!(names.contains(&"dawnsight_capture_video_clip".to_string()));
    assert!(names.contains(&"dawnsight_capture_audio_clip".to_string()));

    // 2. Happy paths: silent video with quality & audio (default WAV and explicit track selection).
    let video = chat.call(
        "dawnsight_capture_video_clip",
        json!({
            "startMs": 1_000,
            "endMs": 3_000,
            "quality": "high"
        }),
        "video_clip",
        &mut log,
    );
    assert!(!is_tool_error(&video), "video clip failed: {video}");
    assert_eq!(video["content"][1]["type"], "resource");
    assert_eq!(video["content"][1]["resource"]["mimeType"], "video/mp4");
    assert!(video["content"][1]["resource"]["uri"]
        .as_str()
        .is_some_and(|uri| uri.ends_with(".mp4")));
    assert_eq!(
        video["content"][1]["resource"]["blob"],
        "Zml4dHVyZS1tcDQtZGF0YQ=="
    );
    assert!(video["content"][0]["text"]
        .as_str()
        .is_some_and(|t| t.contains("quality: high") && t.contains("audio: none")));
    assert!(!video.to_string().contains("Fixture.Show"));

    let default_wav = chat.call(
        "dawnsight_capture_audio_clip",
        json!({ "startMs": 1_000, "endMs": 4_000 }),
        "audio_clip_default_wav",
        &mut log,
    );
    assert!(
        !is_tool_error(&default_wav),
        "default_wav clip failed: {default_wav}"
    );
    assert_eq!(default_wav["content"][1]["type"], "audio");
    assert_eq!(default_wav["content"][1]["mimeType"], "audio/wav");
    assert_eq!(default_wav["content"][1]["data"], "UklGRmZpeHR1cmUtd2F2");
    assert!(default_wav["content"][0]["text"]
        .as_str()
        .is_some_and(|t| t.contains("format: wav") && t.contains("audioTrackIndex: 0")));

    let unsupported = chat.call(
        "dawnsight_capture_audio_clip",
        json!({ "startMs": 1_000, "endMs": 4_000, "format": "mp3" }),
        "audio_clip_unsupported",
        &mut log,
    );
    assert!(is_tool_error(&unsupported));

    let wav = chat.call(
        "dawnsight_capture_audio_clip",
        json!({
            "beforeSec": 3,
            "format": "wav",
            "audioTrackIndex": 1
        }),
        "audio_clip_wav",
        &mut log,
    );
    assert!(!is_tool_error(&wav), "wav clip failed: {wav}");
    assert_eq!(wav["content"][1]["type"], "audio");
    assert_eq!(wav["content"][1]["mimeType"], "audio/wav");
    assert!(wav["content"][0]["text"]
        .as_str()
        .is_some_and(|t| t.contains("format: wav") && t.contains("audioTrackIndex: 1")));

    // 3. Boundary & invalid input checks (spoiler, bad range, over-duration, bad enum/track).
    for (tool, args) in [
        (
            "dawnsight_capture_video_clip",
            json!({ "startMs": 1_000, "endMs": 9_999_999 }),
        ),
        (
            "dawnsight_capture_video_clip",
            json!({ "startMs": 4_000, "endMs": 2_000 }),
        ),
        ("dawnsight_capture_video_clip", json!({ "startMs": 1_000 })),
        (
            "dawnsight_capture_video_clip",
            json!({ "startMs": 0, "endMs": 3_000, "quality": "4k" }),
        ),
        (
            "dawnsight_capture_audio_clip",
            json!({ "startMs": 0, "endMs": 3_000, "format": "flac" }),
        ),
        (
            "dawnsight_capture_audio_clip",
            json!({ "startMs": 0, "endMs": 3_000, "audioTrackIndex": 99 }),
        ),
    ] {
        let err = chat.call(tool, args, "boundary", &mut log);
        assert!(is_tool_error(&err), "expected error for {tool}: {err}");
        assert!(!err.to_string().contains("Fixture.Show"));
    }

    // 4. Unauthorized contexts: consent off, subtitle-workshop, and chapter task reject both tools.
    let mut no_consent = McpDriver::spawn_profile_with_video(&fixture, &mut log, "chat", false);
    let no_consent_names = list_names(&mut no_consent, &mut log);
    assert!(!no_consent_names.contains(&"dawnsight_capture_video_clip".to_string()));
    assert!(!no_consent_names.contains(&"dawnsight_capture_audio_clip".to_string()));
    assert!(is_tool_error(&no_consent.call(
        "dawnsight_capture_audio_clip",
        json!({ "beforeSec": 2 }),
        "denied",
        &mut log,
    )));
    assert!(is_tool_error(&no_consent.call(
        "dawnsight_capture_video_clip",
        json!({ "beforeSec": 2 }),
        "denied",
        &mut log,
    )));

    let mut workshop =
        McpDriver::spawn_profile_with_video(&fixture, &mut log, "subtitle-workshop", true);
    let workshop_names = list_names(&mut workshop, &mut log);
    assert!(!workshop_names.contains(&"dawnsight_capture_video_clip".to_string()));
    assert!(!workshop_names.contains(&"dawnsight_capture_audio_clip".to_string()));
    assert!(is_tool_error(&workshop.call(
        "dawnsight_capture_audio_clip",
        json!({ "beforeSec": 2 }),
        "denied",
        &mut log,
    )));

    let mut chapter = McpDriver::spawn(&fixture, &mut log);
    let chapter_names = list_names(&mut chapter, &mut log);
    assert!(!chapter_names.contains(&"dawnsight_capture_video_clip".to_string()));
    assert!(!chapter_names.contains(&"dawnsight_capture_audio_clip".to_string()));
    assert!(is_tool_error(&chapter.call(
        "dawnsight_capture_video_clip",
        json!({ "beforeSec": 2 }),
        "denied",
        &mut log,
    )));

    // 5. Standard MCP initialize negotiates 2025-03-26+ versions and adapts
    //    audio delivery cleanly for Antigravity (offloaded resource) vs Codex (inline audio).
    let mut codex_client = McpDriver::spawn_profile_with_video(&fixture, &mut log, "chat", true);
    codex_client.modern = false;
    let codex_init = codex_client.request(
        "initialize",
        json!({
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": { "name": "codex-mcp-client", "version": "0.177.1" }
        }),
        "codex_init",
        None,
        &mut log,
    );
    assert_eq!(codex_init["result"]["protocolVersion"], "2025-06-18");
    codex_client.notify(
        "notifications/initialized",
        json!({}),
        "initialized",
        &mut log,
    );
    let codex_audio = codex_client.call(
        "dawnsight_capture_audio_clip",
        json!({ "startMs": 1_000, "endMs": 3_000 }),
        "codex_audio",
        &mut log,
    );
    assert!(
        !is_tool_error(&codex_audio),
        "codex audio failed: {codex_audio}"
    );
    assert_eq!(codex_audio["content"][1]["type"], "audio");
    assert_eq!(codex_audio["content"][1]["mimeType"], "audio/wav");

    let mut agy_client = McpDriver::spawn_profile_with_video(&fixture, &mut log, "chat", true);
    agy_client.modern = false;
    let agy_init = agy_client.request(
        "initialize",
        json!({
            "protocolVersion": "2025-11-25",
            "capabilities": {},
            "clientInfo": { "name": "antigravity-client", "version": "v1.0.0" }
        }),
        "agy_init",
        None,
        &mut log,
    );
    assert_eq!(agy_init["result"]["protocolVersion"], "2025-11-25");
    assert!(agy_init["result"]["instructions"]
        .as_str()
        .is_some_and(|text| text.contains(dawnsight_mcp::CHAT_GENUI_GUIDANCE)));
    agy_client.notify(
        "notifications/initialized",
        json!({}),
        "initialized",
        &mut log,
    );
    let agy_audio = agy_client.call(
        "dawnsight_capture_audio_clip",
        json!({ "startMs": 1_000, "endMs": 3_000 }),
        "agy_audio",
        &mut log,
    );
    assert!(!is_tool_error(&agy_audio), "agy audio failed: {agy_audio}");
    assert_eq!(agy_audio["content"][1]["type"], "resource");
    assert_eq!(agy_audio["content"][1]["resource"]["mimeType"], "audio/wav");
    assert!(agy_audio["content"][1]["resource"]["uri"]
        .as_str()
        .is_some_and(|uri| uri.ends_with(".wav")));
    assert_eq!(
        agy_audio["content"][1]["resource"]["blob"],
        "UklGRmZpeHR1cmUtd2F2"
    );

    // 6. Modern MCP 2026-07-28 server/discover returns ttlMs + cacheScope
    //    (required by strict rmcp clients like Codex) and honors clientInfo
    //    from _meta for audio delivery adaptation.
    let mut modern_agy = McpDriver::spawn_profile_with_video(&fixture, &mut log, "chat", true);
    let discover = modern_agy.request(
        "server/discover",
        json!({
            "_meta": {
                "io.modelcontextprotocol/protocolVersion": "2026-07-28",
                "io.modelcontextprotocol/clientCapabilities": {},
                "io.modelcontextprotocol/clientInfo": { "name": "antigravity-client", "version": "v1.0.0" }
            }
        }),
        "modern_discover",
        None,
        &mut log,
    );
    assert_eq!(
        discover["result"]["instructions"],
        agy_init["result"]["instructions"]
    );
    assert_eq!(discover["result"]["ttlMs"], 0);
    assert_eq!(discover["result"]["cacheScope"], "private");
    let modern_agy_audio = modern_agy.call(
        "dawnsight_capture_audio_clip",
        json!({ "startMs": 1_000, "endMs": 3_000 }),
        "modern_agy_audio",
        &mut log,
    );
    assert!(!is_tool_error(&modern_agy_audio));
    assert_eq!(modern_agy_audio["content"][1]["type"], "resource");
    assert_eq!(
        modern_agy_audio["content"][1]["resource"]["mimeType"],
        "audio/wav"
    );

    log.final_status(chat.turn, "completed", None);
    assert_jsonl_contract(&log, "completed");
}

#[test]
fn queued_captures_leave_room_for_reads_and_share_duplicate_frames() {
    let f = fixture("queued-captures");
    let mut log = JsonlLog::new(
        &f.root,
        "queued_captures",
        f.context.task_id,
        f.context.attempt_id,
    );
    let mut snapshot = dawnsight_mcp::read_snapshot(&f.snapshot_path).unwrap();
    snapshot.online = None;
    dawnsight_mcp::write_snapshot(&f.snapshot_path, &snapshot).unwrap();
    let claims = f.capture_dir.join("decode-once");
    fs::create_dir(&claims).unwrap();
    fs::write(claims.join("pause"), []).unwrap();
    let mut chat = McpDriver::spawn(&f, &mut log);
    chat.modern = false;
    let listed = chat.initialize(&mut log);
    let name = "dawnsight_capture_frames";
    assert!(listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .any(|t| t["name"] == name));

    // Hold the first decode until a later context query completes. No timing
    // threshold: returning a frame first fails the request ID check.
    let queued_id = chat.turn + 2;
    for (id, ms) in [(101, 100), (102, 100), (queued_id, 200), (103, 300)] {
        let call = json!({"jsonrpc":"2.0","id":id,"method":"tools/call",
            "params":{"name":name,"arguments":{"timestampsMs":[ms]}}});
        writeln!(chat.stdin, "{call}").unwrap();
    }
    let context = "dawnsight_get_playback_context";
    let first = chat.call(context, json!({}), "while_busy", &mut log);
    assert_eq!(text_payload(&first)["anchor"]["positionMs"], 2_000);
    chat.notify(
        "notifications/cancelled",
        json!({"requestId":queued_id}),
        "cancel_queued",
        &mut log,
    );
    // Immediately reuse the cancelled request ID. Its old job must be gone.
    let second = chat.call(context, json!({}), "reuse_id", &mut log);
    assert_eq!(text_payload(&second), text_payload(&first));
    fs::remove_file(claims.join("pause")).unwrap();
    let mut ids = Vec::new();
    for _ in 0..3 {
        let mut line = String::new();
        chat.stdout.read_line(&mut line).unwrap();
        let response: Value = serde_json::from_str(&line).unwrap();
        assert_eq!(response["result"]["content"][1]["type"], "image");
        ids.push(response["id"].as_u64().unwrap());
    }
    ids.sort_unstable();
    assert_eq!(ids, [101, 102, 103]);
    assert!(claims.join("100").exists() && claims.join("300").exists());
    assert!(!claims.join("200").exists());
    log.final_status(chat.turn, "completed", None);
    assert_jsonl_contract(&log, "completed");
}

#[test]
fn local_chat_transcript_reads_refresh_the_selected_track_and_respect_cutoffs() {
    let f = fixture("track-refresh");
    let mut log = JsonlLog::new(
        &f.root,
        "track_refresh",
        f.context.task_id,
        f.context.attempt_id,
    );
    let media = Path::new(&f.context.media_path);
    let sidecar = media.with_extension("srt");
    let mut snapshot = dawnsight_mcp::read_snapshot(&f.snapshot_path).unwrap();
    snapshot.online = None;
    snapshot.anchor.as_mut().unwrap().subtitle_choice_id =
        Some(format!("sidecar:{}", sidecar.display()));
    dawnsight_mcp::write_snapshot(&f.snapshot_path, &snapshot).unwrap();
    let mut chat = McpDriver::spawn(&f, &mut log);
    let list = chat.initialize(&mut log);
    let window = "dawnsight_get_transcript_window";
    let search = "dawnsight_search_transcript";
    let collect = "dawnsight_collect_chapter_evidence";
    for name in [window, search, collect] {
        assert!(list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["name"] == name));
    }
    let initial = chat.call(window, json!({}), "initial", &mut log);
    assert!(text_payload(&initial)["lines"][0]["text"]
        .as_str()
        .unwrap()
        .contains("雨夜"));
    let query = json!({"query":"雨夜"});
    let hit = chat.call(search, query.clone(), "search", &mut log);
    assert_eq!(text_payload(&hit)["totalMatches"], 1);
    let interval = json!({"startMs":0, "endMs":4000, "throughMs":2500});
    let evidence = chat.call(collect, interval.clone(), "cutoff", &mut log);
    assert_eq!(text_payload(&evidence)["totalCues"], 1);
    assert!(!evidence.to_string().contains("调查"));

    write_subtitle_fixture(media, "换轨后的台词", "越界台词");
    let updated = chat.call(search, query, "replace", &mut log);
    assert_eq!(text_payload(&updated)["totalMatches"], 0);
    let refreshed = chat.call(collect, interval, "refresh", &mut log);
    assert_eq!(
        text_payload(&refreshed)["evidence"][0]["text"],
        "换轨后的台词"
    );
    assert!(!refreshed.to_string().contains("越界台词"));
    fs::remove_file(&sidecar).unwrap();
    let deleted = chat.call(window, json!({}), "delete", &mut log);
    assert!(is_tool_error(&deleted));
    assert!(!deleted.to_string().contains("换轨后的台词"));
    assert!(!deleted.to_string().contains("Fixture.Show"));
    write_subtitle_fixture(media, "恢复后的台词", "下一句");
    let restored = chat.call(window, json!({}), "recover", &mut log);
    assert_eq!(text_payload(&restored)["lines"][0]["text"], "恢复后的台词");
    log.final_status(chat.turn, "completed", None);
    assert_jsonl_contract(&log, "completed");
}

fn publish_chat_turn(f: &Fixture, turn: u32, update: impl FnOnce(&mut PromptAnchor)) {
    let mut snapshot = dawnsight_mcp::read_snapshot(&f.snapshot_path).unwrap();
    snapshot.online = None;
    let anchor = snapshot.anchor.as_mut().unwrap();
    update(anchor);
    anchor.sent_at_ms = u128::from(turn);
    snapshot.updated_at_ms = anchor.sent_at_ms;
    snapshot.session = Some(dawnsight_mcp::SessionPolicy {
        turn,
        media_path: Some(anchor.media_path.clone()),
        library_warmed_turn: 1,
        library_warm_every: 5,
    });
    dawnsight_mcp::write_snapshot(&f.snapshot_path, &snapshot).unwrap();
}

#[test]
fn chat_followups_reapply_windows_search_pages_and_evidence_cutoffs() {
    for modern in [true, false] {
        let scenario = if modern {
            "followup-modern"
        } else {
            "followup-legacy"
        };
        let f = fixture(scenario);
        let mut log = JsonlLog::new(&f.root, scenario, f.context.task_id, f.context.attempt_id);
        let media = Path::new(&f.context.media_path);
        write_subtitle_fixture(media, "ÉTÉ 第一句", "été 第二句");
        let publish = |turn, position, radius, duration| {
            publish_chat_turn(&f, turn, |anchor| {
                anchor.subtitle_choice_id =
                    Some(format!("sidecar:{}", media.with_extension("srt").display()));
                anchor.position_ms = position;
                anchor.duration_ms = Some(duration);
                anchor.transcript_window_radius_sec = Some(radius);
            });
        };
        publish(1, 1000, 3, 12000);
        let mut chat = McpDriver::spawn(&f, &mut log);
        chat.modern = modern;
        let list = chat.initialize(&mut log);
        let window = "dawnsight_get_transcript_window";
        let search = "dawnsight_search_transcript";
        let collect = "dawnsight_collect_chapter_evidence";
        for name in [window, search, collect] {
            assert!(list["result"]["tools"]
                .as_array()
                .unwrap()
                .iter()
                .any(|t| t["name"] == name));
        }
        let mut read = |name, args| text_payload(&chat.call(name, args, "followup", &mut log));
        let first = read(window, json!({}));
        assert_eq!(first["lines"].as_array().unwrap().len(), 2);
        let query = json!({"query":"Été","limit":1});
        let page = read(search, query.clone());
        assert_eq!(page["totalMatches"], 2);
        assert_eq!(page["nextOffset"], 1);
        assert_eq!(page["matches"][0]["hit"]["text"], "ÉTÉ 第一句");
        let mut range = json!({"startMs":0,"endMs":4000,"throughMs":3000});
        assert_eq!(read(collect, range.clone())["totalCues"], 2);

        publish(2, 3000, 1, 12000);
        let next = read(window, json!({}));
        assert_eq!(next["anchorMs"], 3000);
        assert_eq!(next["centerMs"], 3000);
        assert_eq!(next["lines"], json!([{"startMs":2000,"text":"été 第二句"}]));
        let last = read(
            search,
            json!({"query":"Été","offset":page["nextOffset"],"limit":1}),
        );
        assert_eq!(last["totalMatches"], 2);
        assert!(last["nextOffset"].is_null());
        assert_eq!(last["matches"][0]["hit"]["text"], "été 第二句");
        // The same cached cue crossed the focus between the two turns.
        let mut first_hit = page["matches"][0]["hit"].clone();
        assert_eq!(
            first_hit.as_object_mut().unwrap().remove("afterFocus"),
            Some(json!(true))
        );
        assert_eq!(last["matches"][0]["before"][0], first_hit);
        range["throughMs"] = json!(2999);
        let cut = read(collect, range);
        assert_eq!(cut["totalCues"], 1);
        assert!(!cut.to_string().contains("第二句"));

        publish(3, 1000, 1, 2000);
        let short = read(search, query);
        assert_eq!(short["totalMatches"], 1);
        assert!(short["nextOffset"].is_null());
        assert!(!short.to_string().contains("第二句"));
        log.final_status(chat.turn, "completed", None);
        assert_jsonl_contract(&log, "completed");
    }
}

#[test]
fn chat_followups_never_deliver_prior_subtitles_after_replacement_or_revocation() {
    let f = fixture("followup-source");
    let mut log = JsonlLog::new(
        &f.root,
        "followup-source",
        f.context.task_id,
        f.context.attempt_id,
    );
    let media = Path::new(&f.context.media_path);
    let track = media.with_extension("srt");
    let second = f.root.join("Fixture.Show.S01E02.mp4");
    let other = media.with_extension("en.srt");
    write_subtitle_fixture(media, "旧字幕", "第二句");
    fs::write(
        &other,
        "1\n00:00:00,500 --> 00:00:01,500\nAlternate track\n",
    )
    .unwrap();
    let original = dawnsight_mcp::read_snapshot(&f.snapshot_path).unwrap();
    let publish = |turn, path: &Path, choice: Option<&Path>| {
        publish_chat_turn(&f, turn, |anchor| {
            anchor.media_path = path.to_string_lossy().into_owned();
            anchor.episode = Some(if path == media { 1 } else { 2 });
            anchor.subtitle_choice_id = choice.map(|p| format!("sidecar:{}", p.display()));
        });
    };
    publish(1, media, Some(&track));
    let mut chat = McpDriver::spawn(&f, &mut log);
    chat.initialize(&mut log);
    let window = "dawnsight_get_transcript_window";
    let mut read = |phase| chat.call(window, json!({}), phase, &mut log);
    assert_eq!(text_payload(&read("prime"))["lines"][0]["text"], "旧字幕");

    // In-place edits can preserve both length and mtime, including on Unix.
    let old = fs::metadata(&track).unwrap();
    write_subtitle_fixture(media, "新字幕", "第二句");
    File::options()
        .write(true)
        .open(&track)
        .unwrap()
        .set_modified(old.modified().unwrap())
        .unwrap();
    let now = fs::metadata(&track).unwrap();
    assert_eq!(old.modified().unwrap(), now.modified().unwrap());
    assert_eq!(old.len(), now.len());
    publish(2, media, Some(&track));
    assert_eq!(text_payload(&read("edited"))["lines"][0]["text"], "新字幕");
    publish(3, media, Some(&other));
    assert_eq!(
        text_payload(&read("switch"))["lines"][0]["text"],
        "Alternate track"
    );
    fs::remove_file(&other).unwrap();
    publish(4, media, Some(&other));
    assert!(is_tool_error(&read("deleted")));
    publish(5, media, Some(&track));
    assert_eq!(
        text_payload(&read("restored"))["lines"][0]["text"],
        "新字幕"
    );
    publish(6, media, None);
    assert!(is_tool_error(&read("unselected")));
    publish(7, media, Some(&track));
    assert_eq!(
        text_payload(&read("reselected"))["lines"][0]["text"],
        "新字幕"
    );
    // The previously selected file is not a valid choice for the next episode.
    publish(8, &second, Some(&track));
    assert!(is_tool_error(&read("foreign")));
    publish(9, &second, Some(&second.with_extension("srt")));
    assert!(text_payload(&read("episode"))["lines"][0]["text"]
        .as_str()
        .unwrap()
        .contains("图书馆"));

    // A legacy chapter host can replace a chat snapshot in this same process.
    write_chapter_task_snapshot(&f.snapshot_path, &original, &f.context).unwrap();
    let scoped = chat.request("tools/list", json!({}), "chapter", None, &mut log);
    let seek = "dawnsight_seek_playback";
    assert!(!scoped["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .any(|t| t["name"] == seek));
    assert!(is_tool_error(&chat.call(
        seek,
        json!({"positionMs":0}),
        "denied",
        &mut log
    )));
    let chapter = chat.call(window, json!({}), "chapter_window", &mut log);
    assert_eq!(
        text_payload(&chapter)["lines"][1]["text"],
        "固定字幕：两人决定继续调查。"
    );

    // No session fields on an older chat snapshot. A missing online transcript
    // must not fall back to the previously selected local file.
    let mut online = original;
    online.online.as_mut().unwrap().transcript = None;
    dawnsight_mcp::write_snapshot(&f.snapshot_path, &online).unwrap();
    let missing = chat.call(window, json!({}), "online", &mut log);
    assert!(is_tool_error(&missing));
    assert!(!missing.to_string().contains("图书馆"));
    log.final_status(chat.turn, "completed", None);
    assert_jsonl_contract(&log, "completed");
    assert!(!fs::read_to_string(&log.path).unwrap().contains("新字幕"));
}

#[cfg(target_os = "linux")]
fn corrupt_media_in_place_preserving_mtime(media: &Path) {
    use std::os::unix::fs::MetadataExt;

    let mut file = File::options().write(true).open(media).unwrap();
    let before = file.metadata().unwrap();
    let modified = before.modified().unwrap();
    file.write_all(&vec![0; before.len() as usize]).unwrap();
    // A fast run can still be in the same filesystem clock tick as the copy.
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        file.set_modified(modified).unwrap();
        let after = file.metadata().unwrap();
        assert_eq!(after.ino(), before.ino());
        assert_eq!(after.len(), before.len());
        assert_eq!(after.modified().unwrap(), modified);
        if (after.ctime(), after.ctime_nsec()) != (before.ctime(), before.ctime_nsec()) {
            break;
        }
        assert!(Instant::now() < deadline, "file ctime did not advance");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn native_chat_stills_match_fresh_batches_across_seeks_and_file_replacement() {
    let f = fixture("native-still-session");
    let mut log = JsonlLog::new(
        &f.root,
        "native_still_session",
        f.context.task_id,
        f.context.attempt_id,
    );
    let mut snapshot = dawnsight_mcp::read_snapshot(&f.snapshot_path).unwrap();
    snapshot.online = None;
    let anchor = snapshot.anchor.as_mut().unwrap();
    anchor.position_ms = 999;
    anchor.duration_ms = Some(1_000);
    dawnsight_mcp::write_snapshot(&f.snapshot_path, &snapshot).unwrap();

    let media = Path::new(&f.context.media_path);
    let samples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../dawnsight-player/tests/fixtures");
    let name = "dawnsight_capture_frames";
    let mut chat = McpDriver::spawn_with_capture(&f, &mut log, "chat", false, false);
    chat.modern = false;
    let visible = |list: &Value| {
        list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["name"] == name)
    };
    assert!(visible(&chat.initialize(&mut log)));
    for (file, first) in [("h264_10bit.mkv", 100), ("hevc_10bit.mp4", 200)] {
        // Replace the file without changing the anchor or the chat process.
        // Start at a new point, then request points cached for the previous file.
        fs::rename(media, f.root.join(format!("retired-{first}"))).unwrap();
        fs::copy(samples.join(file), media).unwrap();
        let times = [0, first, 301, 302, 701, 950, 999];
        let mut fresh = McpDriver::spawn_with_capture(&f, &mut log, "chat", false, false);
        assert!(visible(&fresh.initialize(&mut log)));
        let batch = fresh.call(name, json!({"timestampsMs":times}), "reference", &mut log);
        assert!(!is_tool_error(&batch));
        drop(fresh);
        let frames: Vec<_> = batch["content"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|block| block["type"] == "image")
            .collect();
        assert_eq!(frames.len(), times.len());
        assert!(frames[0] != frames[4]);
        // 301 and 302 ms share a presentation. 999 ms must use the last frame.
        assert!(frames[2] == frames[3] && frames[5] == frames[6]);

        let mut batches = McpDriver::spawn_with_capture(&f, &mut log, "chat", false, false);
        assert!(visible(&batches.initialize(&mut log)));
        for (phase, indices) in [
            ("first_batch", &[0, 1][..]),
            ("adjacent", &[2, 4]),
            ("overlap", &[4, 5, 6]),
            ("backward", &[3, 5, 6]),
            ("all_cached", &[3, 5, 6]),
        ] {
            let points: Vec<_> = indices.iter().map(|&i| times[i]).collect();
            let result = batches.call(name, json!({"timestampsMs":points}), phase, &mut log);
            assert!(!is_tool_error(&result), "{file} {phase}");
            let images = result["content"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|block| block["type"] == "image");
            assert!(
                images.eq(indices.iter().map(|&i| frames[i])),
                "unexpected frames for {file} {phase} at {points:?} ms"
            );
        }
        #[cfg(target_os = "linux")]
        {
            corrupt_media_in_place_preserving_mtime(media);
            let stale = batches.call(
                name,
                json!({"timestampsMs":[302, 950, 999]}),
                "in_place_replacement",
                &mut log,
            );
            assert!(is_tool_error(&stale));
            assert_eq!(stale["content"].as_array().unwrap().len(), 1);
            assert_eq!(stale["content"][0]["type"], "text");
            assert!(!stale.to_string().contains("Fixture.Show"));
            fs::copy(samples.join(file), media).unwrap();
        }
        drop(batches);

        // Leave 0 uncached for a backward seek after draining delayed pictures.
        for i in [1, 2, 3, 4, 5, 6, 0] {
            let at = times[i];
            let one = chat.call(name, json!({"timestampsMs":[at]}), "single", &mut log);
            assert_eq!(one["content"][1]["mimeType"], "image/jpeg");
            assert!(
                &one["content"][1] == frames[i],
                "unexpected frame at {at} ms"
            );
        }
    }

    let outside = chat.call(name, json!({"timestampsMs":[1000]}), "outside", &mut log);
    assert!(is_tool_error(&outside));
    snapshot.capabilities.as_mut().unwrap().vision_capable = false;
    dawnsight_mcp::write_snapshot(&f.snapshot_path, &snapshot).unwrap();
    let denied = chat.call(name, json!({"timestampsMs":[0]}), "revoked", &mut log);
    assert!(is_tool_error(&denied));
    assert_eq!(denied["content"].as_array().unwrap().len(), 1);
    assert_eq!(denied["content"][0]["type"], "text");
    assert!(!visible(&chat.request(
        "tools/list",
        json!({}),
        "revoked_list",
        None,
        &mut log
    )));
    log.final_status(chat.turn, "completed", None);
    assert_jsonl_contract(&log, "completed");
}

#[test]
fn chat_stills_reuse_only_matching_turn_file_and_render_options() {
    let f = fixture("still-reuse");
    let mut log = JsonlLog::new(
        &f.root,
        "still_reuse",
        f.context.task_id,
        f.context.attempt_id,
    );
    let mut snapshot = dawnsight_mcp::read_snapshot(&f.snapshot_path).unwrap();
    snapshot.online = None;
    let write =
        |s: &DawnsightMcpSnapshot| dawnsight_mcp::write_snapshot(&f.snapshot_path, s).unwrap();
    write(&snapshot);
    let mut chat = McpDriver::spawn(&f, &mut log);
    let name = "dawnsight_capture_frames";
    let list = chat.initialize(&mut log);
    assert!(list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .any(|t| t["name"] == name));
    let file = f.capture_dir.join("frame.jpg");
    let first = chat.call(name, json!({"timestampsMs":[300,100]}), "first", &mut log);
    assert!(!is_tool_error(&first));
    // Only the test decoder loses access. The media file and authorization
    // remain identical, so successful reads prove no second decode occurred.
    fs::remove_file(&file).unwrap();
    let one = json!({"timestampsMs":[100]});
    let hit = chat.call(name, one.clone(), "subset", &mut log);
    assert_eq!(hit["content"][1], first["content"][1]);
    assert_eq!(hit["content"][2]["text"], "frame 0 @ 0.1s");
    for args in [
        json!({"timestampsMs":[100],"width":320}),
        json!({"timestampsMs":[100],"width":768,"quality":"high"}),
        json!({"timestampsMs":[100],"crop":{"x":0,"y":0,"width":0.5,"height":1}}),
        json!({"timestampsMs":[100],"format":"png"}),
        json!({"timestampsMs":[200]}),
        json!({"timestampsMs":[100,100]}),
    ] {
        assert!(is_tool_error(&chat.call(
            name,
            args,
            "miss_or_invalid",
            &mut log
        )));
    }
    fs::write(&file, b"new frame").unwrap();
    let mixed = chat.call(
        name,
        json!({"timestampsMs":[300,100,200]}),
        "mixed",
        &mut log,
    );
    assert_eq!(mixed["content"][1], first["content"][1]);
    assert_ne!(mixed["content"][3], first["content"][1]);
    assert_eq!(mixed["content"][5], first["content"][3]);
    fs::remove_file(&file).unwrap();
    let mut other = McpDriver::spawn(&f, &mut log);
    assert!(is_tool_error(&other.call(
        name,
        one.clone(),
        "other_session",
        &mut log
    )));
    snapshot.capabilities.as_mut().unwrap().vision_capable = false;
    write(&snapshot);
    let denied = chat.call(name, one.clone(), "revoked", &mut log);
    assert_eq!(denied["content"][0]["text"], "该工具未对当前任务开放");
    snapshot.capabilities.as_mut().unwrap().vision_capable = true;
    write(&snapshot);
    assert!(is_tool_error(&chat.call(
        name,
        one.clone(),
        "regranted",
        &mut log
    )));
    for step in ["turn", "file"] {
        fs::write(&file, FRAME_JPEG).unwrap();
        assert!(!is_tool_error(&chat.call(
            name,
            one.clone(),
            "fresh",
            &mut log
        )));
        fs::remove_file(&file).unwrap();
        if step == "turn" {
            snapshot.anchor.as_mut().unwrap().sent_at_ms += 1;
            write(&snapshot);
        } else {
            fs::write(&f.context.media_path, b"replacement").unwrap();
        }
        let miss = chat.call(name, one.clone(), step, &mut log);
        assert!(is_tool_error(&miss));
        assert!(!miss.to_string().contains("Fixture.Show"));
    }
    log.final_status(chat.turn, "completed", None);
    assert_jsonl_contract(&log, "completed");
}

#[test]
fn chat_stills_charge_cached_bytes_to_the_request_budget() {
    let f = fixture("still-reuse-budget");
    let mut log = JsonlLog::new(
        &f.root,
        "still_budget",
        f.context.task_id,
        f.context.attempt_id,
    );
    let mut snapshot = dawnsight_mcp::read_snapshot(&f.snapshot_path).unwrap();
    snapshot.online = None;
    dawnsight_mcp::write_snapshot(&f.snapshot_path, &snapshot).unwrap();
    let mut chat = McpDriver::spawn(&f, &mut log);
    let name = "dawnsight_capture_frames";
    chat.initialize(&mut log);
    let file = f.capture_dir.join("frame.jpg");
    let cap = dawnsight_core::tool_contract::stills::MAX_BYTES;
    fs::write(&file, vec![1; cap / 2 + 1]).unwrap();
    let first = chat.call(name, json!({"timestampsMs":[100]}), "first", &mut log);
    assert!(!is_tool_error(&first));
    fs::write(&file, vec![2; cap / 2]).unwrap();
    let over = chat.call(name, json!({"timestampsMs":[100,200]}), "over", &mut log);
    assert!(is_tool_error(&over));
    assert!(over["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("超出限制"));
    assert!(!is_tool_error(&chat.call(
        name,
        json!({"timestampsMs":[200]}),
        "evict",
        &mut log
    )));
    fs::remove_file(file).unwrap();
    assert!(is_tool_error(&chat.call(
        name,
        json!({"timestampsMs":[100]}),
        "evicted",
        &mut log
    )));
    assert!(!is_tool_error(&chat.call(
        name,
        json!({"timestampsMs":[200]}),
        "retained",
        &mut log
    )));
    log.final_status(chat.turn, "completed", None);
    assert_jsonl_contract(&log, "completed");
}

#[test]
fn stills_support_explicit_batches_limits_and_legacy_clients() {
    let fixture = fixture("adaptive-stills");
    let mut log = JsonlLog::new(
        &fixture.root,
        "adaptive_stills",
        fixture.context.task_id,
        fixture.context.attempt_id,
    );
    let mut snapshot = dawnsight_mcp::read_snapshot(&fixture.snapshot_path).expect("snapshot");
    snapshot.online = None;
    dawnsight_mcp::write_snapshot(&fixture.snapshot_path, &snapshot).expect("chat snapshot");
    let name = "dawnsight_capture_frames";
    let mut chat = McpDriver::spawn(&fixture, &mut log);
    let mut legacy = McpDriver::spawn(&fixture, &mut log);
    legacy.modern = false;
    for driver in [&mut chat, &mut legacy] {
        let list = driver.initialize(&mut log);
        let tool = list["result"]["tools"]
            .as_array()
            .expect("tools")
            .iter()
            .find(|t| t["name"] == name)
            .expect("capture");
        let props = &tool["inputSchema"]["properties"];
        assert_eq!(props["maxFrames"]["maximum"], 30);
        assert_eq!(props["fps"]["maximum"], 12.0);
        assert_eq!(props["quality"]["default"], "standard");
        let batch=driver.call(name,json!({"timestampsMs":[1250,25],"quality":"high","crop":{"x":0.5,"y":0,"width":0.5,"height":1}}),"batch",&mut log);
        assert_eq!(batch["content"][2]["text"], "frame 0 @ 0.025s");
        assert_eq!(batch["content"][4]["text"], "frame 1 @ 1.250s");
        assert_eq!(batch["content"][1]["mimeType"], "image/jpeg");
    }
    let dense = chat.call(
        name,
        json!({"centerMs":2000,"radiusSec":1,"fps":12,"maxFrames":30}),
        "dense",
        &mut log,
    );
    assert_eq!(dense["content"].as_array().expect("content").len(), 51);
    let capped = chat.call(
        name,
        json!({"centerMs":2000,"radiusSec":1,"fps":12}),
        "cap",
        &mut log,
    );
    assert_eq!(capped["content"].as_array().expect("content").len(), 31);
    fs::write(fixture.capture_dir.join("frame.png"), b"\x89PNG\r\n\x1a\n").expect("png");
    let png = chat.call(name, json!({"quality":"original"}), "original", &mut log);
    assert_eq!(png["content"][1]["mimeType"], "image/png");
    for args in [
        json!({"timestampsMs":[]}),
        json!({"timestampsMs":[2,2]}),
        json!({"timestampsMs":[0,1],"maxFrames":1}),
        json!({"timestampsMs":[2],"fps":1}),
        json!({"quality":"original","format":"jpeg"}),
        json!({"format":"svg"}),
        json!({"crop":{"x":0.8,"y":0,"width":0.4,"height":1}}),
        json!({"width":0}),
        json!({"maxFrames":31}),
        json!({"fps":13}),
        json!({"mode":"bad"}),
    ] {
        let result = chat.call(name, args, "invalid", &mut log);
        assert!(is_tool_error(&result));
        assert!(!result.to_string().contains("Fixture.Show"));
    }
    fs::write(
        fixture.capture_dir.join("frame.jpg"),
        vec![1; 3 * 1024 * 1024 + 1],
    )
    .expect("oversize");
    let over = chat.call(name, json!({"timestampsMs":[1,2]}), "budget", &mut log);
    assert!(is_tool_error(&over));
    assert!(over["content"][0]["text"]
        .as_str()
        .is_some_and(|s| s.contains("超出限制")));
    let mut denied = McpDriver::spawn_with_profile(&fixture, &mut log, "subtitle-workshop");
    assert!(!denied.initialize(&mut log)["result"]["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .any(|t| t["name"] == name));
    assert!(is_tool_error(&denied.call(
        name,
        json!({"quality":"original"}),
        "denied",
        &mut log
    )));
    log.final_status(chat.turn, "completed", None);
    assert_jsonl_contract(&log, "completed");
}

#[test]
fn story_memory_tools_enforce_spoiler_bounds_dedup_fallback_and_policy() {
    let fixture = fixture("story-memory-blackbox");
    let mut log = JsonlLog::new(
        &fixture.root,
        "story_memory",
        fixture.context.task_id,
        fixture.context.attempt_id,
    );

    // Strip chapterTask sidecar so this runs as a normal Chat session anchored at S01E01 2_000ms.
    let mut snapshot = dawnsight_mcp::read_snapshot(&fixture.snapshot_path).expect("snapshot");
    snapshot.online = None;
    if let Some(anchor) = snapshot.anchor.as_mut() {
        anchor.subtitle_choice_id = Some(format!(
            "sidecar:{}",
            fixture
                .root
                .join("Fixture.Show.S01E01.srt")
                .to_string_lossy()
        ));
    }
    dawnsight_mcp::write_snapshot(&fixture.snapshot_path, &snapshot).expect("chat snapshot");

    // Pre-seed a future S01E02 reveal directly in SQLite to prove hard spoiler filtering.
    {
        let mut db = Database::open(&fixture.database_path).expect("open fixture db");
        db.record_story_memory(
            "tmdb:tv:1",
            &[],
            &[dawnsight_library::StoryClaimInput {
                kind: "reveal".into(),
                epistemic: "observed".into(),
                status: "resolved".into(),
                subject_name: Some("固定角色".into()),
                object_name: None,
                predicate: Some("真实身份".into()),
                title: "第二集大反转".into(),
                summary: "第二集揭晓固定角色其实是幕后策划者。".into(),
                revealed_season: 1,
                revealed_episode: 2,
                revealed_ms: 1_500,
                occurred_season: Some(1),
                occurred_episode: Some(1),
                occurred_ms: Some(500),
                confidence: 1.0,
                source_agent: "chat".into(),
                evidence: vec![dawnsight_library::StoryEvidenceInput {
                    season: 1,
                    episode: 2,
                    start_ms: 1_500,
                    end_ms: Some(2_000),
                    quote: Some("一切都在计划中".into()),
                    media_type: "subtitle".into(),
                }],
            }],
        )
        .expect("seed future reveal");
    }

    let mut chat = McpDriver::spawn(&fixture, &mut log);
    let listed = chat.initialize(&mut log);
    let tool_names: Vec<&str> = listed["result"]["tools"]
        .as_array()
        .expect("tools")
        .iter()
        .filter_map(|tool| tool["name"].as_str())
        .collect();
    assert!(tool_names.contains(&"dawnsight_query_story"));
    assert!(tool_names.contains(&"dawnsight_record_story_memory"));

    // 1. Cold-start query at S01E01 2_000ms: future Ep 2 reveal MUST be hidden,
    //    and hybrid FTS5 fallback (with keywords + neighbor context) returns S01E01 hits up to 2_000ms only.
    let cold = chat.call(
        "dawnsight_query_story",
        json!({ "query": "为什么决定继续调查？", "keywords": ["继续调查"] }),
        "query_story_cold_start",
        &mut log,
    );
    assert!(!is_tool_error(&cold), "cold query failed: {cold}");
    let cold_payload = text_payload(&cold);
    assert_eq!(cold_payload["spoilerScope"], json!("up_to_anchor"));
    assert_eq!(
        cold_payload["memoryStatus"],
        json!("cold_start_with_transcript_fallback")
    );
    assert_eq!(cold_payload["claims"].as_array().map(Vec::len), Some(0));
    assert!(!cold_payload.to_string().contains("第二集大反转"));
    assert!(cold_payload["transcriptFallback"]
        .as_array()
        .is_some_and(|hits| hits.len() == 1
            && hits[0]["episode"] == json!(1)
            && hits[0]["before"] == json!("固定字幕：门在雨夜打开。")));
    assert_eq!(cold_payload["coverage"]["indexingPending"], json!(false));
    assert!(!cold_payload.to_string().contains("Fixture.Show"));

    // 1b. Traditional dawnsight_get_episode_transcript also enforces host maxSpoilerScope:
    //     requesting S01E02 from an S01E01-anchored Chat session MUST be rejected!
    let ep2_blocked = chat.call(
        "dawnsight_get_episode_transcript",
        json!({ "season": 1, "episode": 2 }),
        "episode_transcript_future_blocked",
        &mut log,
    );
    assert!(
        is_tool_error(&ep2_blocked),
        "future episode transcript must be blocked: {ep2_blocked}"
    );
    assert!(ep2_blocked["content"][0]["text"]
        .as_str()
        .is_some_and(|msg| msg.contains("防剧透")));

    // 2. Record structured entity + aliases + observed claim within anchor ceiling.
    let rec1 = chat.call(
        "dawnsight_record_story_memory",
        json!({
            "entities": [{
                "name": "固定角色",
                "kind": "character",
                "aliases": ["小固"],
                "summary": "雨夜查案的关键人物",
                "firstSeenSeason": 1,
                "firstSeenEpisode": 1,
                "firstSeenMs": 500
            }],
            "claims": [{
                "kind": "event",
                "epistemic": "observed",
                "status": "active",
                "subject": "小固",
                "title": "决定继续调查",
                "summary": "在第一集 00:02 决定继续调查旧案。",
                "revealedSeason": 1,
                "revealedEpisode": 1,
                "revealedMs": 2_000,
                "evidence": [{
                    "season": 1,
                    "episode": 1,
                    "startMs": 2_000,
                    "quote": "固定字幕：固定角色决定继续调查。"
                }]
            }]
        }),
        "record_story_memory",
        &mut log,
    );
    assert!(!is_tool_error(&rec1), "record story failed: {rec1}");
    let rec1_payload = text_payload(&rec1);
    assert_eq!(rec1_payload["entitiesUpserted"], json!(1));
    assert_eq!(rec1_payload["aliasesAdded"], json!(1));
    assert_eq!(rec1_payload["claimsUpserted"], json!(1));
    assert_eq!(rec1_payload["evidenceAdded"], json!(1));

    // 3. Repeat write referencing alias merges idempotently without duplicating claims.
    let rec2 = chat.call(
        "dawnsight_record_story_memory",
        json!({
            "claims": [{
                "kind": "event",
                "epistemic": "observed",
                "subject": "小固",
                "title": "决定继续调查",
                "summary": "在第一集 00:02 坚定表示继续调查旧案。",
                "evidence": [{
                    "season": 1,
                    "episode": 1,
                    "startMs": 2_000,
                    "quote": "固定字幕：固定角色决定继续调查。"
                }]
            }]
        }),
        "record_story_memory_dedup",
        &mut log,
    );
    assert!(!is_tool_error(&rec2), "dedup record failed: {rec2}");
    assert_eq!(text_payload(&rec2)["evidenceAdded"], json!(0));

    // 4. Query by alias retrieves the canonicalized entity, merged claim, and coverage;
    //    future Ep 2 reveal stays hidden even if the model requests full_series without host opt-in!
    let warm = chat.call(
        "dawnsight_query_story",
        json!({ "entity": "小固", "scope": "full_series", "includeTranscriptFallback": false }),
        "query_story_by_alias_clamped",
        &mut log,
    );
    assert!(!is_tool_error(&warm), "alias query failed: {warm}");
    let warm_payload = text_payload(&warm);
    assert_eq!(warm_payload["memoryStatus"], json!("populated"));
    assert_eq!(warm_payload["spoilerScope"], json!("up_to_anchor"));
    assert_eq!(warm_payload["maxAllowedScope"], json!("up_to_anchor"));
    assert_eq!(warm_payload["scopeClamped"], json!(true));
    assert_eq!(
        warm_payload["entities"][0]["displayName"],
        json!("固定角色")
    );
    assert_eq!(warm_payload["claims"].as_array().map(Vec::len), Some(1));
    assert_eq!(warm_payload["claims"][0]["subject"], json!("固定角色"));
    assert_eq!(warm_payload["coverage"]["episodesInScope"], json!(1));
    assert_eq!(
        warm_payload["coverage"]["indexedSubtitleEpisodes"],
        json!(1)
    );
    assert!(!warm_payload.to_string().contains("第二集大反转"));

    // 4b. Partial-success batch: 2 distinct characters sharing alias "陈总" + 1 valid disputed claim +
    //     1 out-of-bounds future claim in the same call -> valid items persist, invalid is rejected per-item.
    let partial = chat.call(
        "dawnsight_record_story_memory",
        json!({
            "entities": [
                { "name": "陈父", "aliases": ["陈总"], "firstSeenSeason": 1, "firstSeenEpisode": 1, "firstSeenMs": 500 },
                { "name": "陈子", "aliases": ["陈总"], "firstSeenSeason": 1, "firstSeenEpisode": 1, "firstSeenMs": 1_000 }
            ],
            "claims": [
                {
                    "kind": "fact",
                    "epistemic": "inferred",
                    "status": "disputed",
                    "subject": "陈父",
                    "title": "旧案关联存疑",
                    "summary": "目前线索表明陈父与旧案可能有关，但尚未证实。"
                },
                {
                    "kind": "reveal",
                    "epistemic": "inferred",
                    "title": "越界未来剧透",
                    "summary": "不应写入",
                    "revealedSeason": 1,
                    "revealedEpisode": 2,
                    "revealedMs": 500
                }
            ]
        }),
        "record_story_partial_batch",
        &mut log,
    );
    assert!(
        !is_tool_error(&partial),
        "partial batch should succeed for valid items: {partial}"
    );
    let partial_payload = text_payload(&partial);
    assert_eq!(partial_payload["acceptedCount"], json!(3));
    assert_eq!(partial_payload["rejectedCount"], json!(1));
    assert_eq!(
        partial_payload["claimResults"][0]["status"],
        json!("accepted")
    );
    assert_eq!(
        partial_payload["claimResults"][1]["status"],
        json!("rejected")
    );

    // Shared alias "陈总" returns both candidates with ambiguousAliases notice (no false merge).
    let ambig = chat.call(
        "dawnsight_query_story",
        json!({ "entity": "陈总", "includeTranscriptFallback": false }),
        "query_story_ambiguous_alias",
        &mut log,
    );
    assert!(!is_tool_error(&ambig), "ambiguous query failed: {ambig}");
    let ambig_payload = text_payload(&ambig);
    assert_eq!(ambig_payload["entities"].as_array().map(Vec::len), Some(2));
    assert_eq!(
        ambig_payload["ambiguousAliases"][0]["candidates"]
            .as_array()
            .map(Vec::len),
        Some(2)
    );

    // 5. Once the host explicitly authorizes full_series on the trusted snapshot,
    //    scope='full_series' is no longer clamped and reveals the pre-seeded S01E02 twist.
    snapshot.anchor.as_mut().expect("anchor").max_spoiler_scope = Some("full_series".into());
    dawnsight_mcp::write_snapshot(&fixture.snapshot_path, &snapshot).expect("full_series snapshot");
    let full = chat.call(
        "dawnsight_query_story",
        json!({ "scope": "full_series", "includeTranscriptFallback": false }),
        "query_story_full_series",
        &mut log,
    );
    assert!(!is_tool_error(&full), "full query failed: {full}");
    let full_payload = text_payload(&full);
    assert_eq!(full_payload["spoilerScope"], json!("full_series"));
    assert_eq!(full_payload["scopeClamped"], json!(false));
    assert_eq!(full_payload["claims"].as_array().map(Vec::len), Some(3));
    assert!(full_payload.to_string().contains("第二集大反转"));

    // 6. Boundary & anti-spoiler write rejections leave SQLite untouched.
    for invalid_args in [
        json!({}),
        json!({
            "claims": [{
                "kind": "fact",
                "epistemic": "observed",
                "title": "缺证据",
                "summary": "observed 必须带证据"
            }]
        }),
        json!({
            "claims": [{
                "kind": "reveal",
                "epistemic": "inferred",
                "title": "越界剧透写入",
                "summary": "试图写入第2集剧透",
                "revealedSeason": 1,
                "revealedEpisode": 2,
                "revealedMs": 500
            }]
        }),
        json!({
            "claims": [{
                "kind": "event",
                "epistemic": "observed",
                "title": "证据越界",
                "summary": "证据超过当前锚点 2000ms",
                "revealedSeason": 1,
                "revealedEpisode": 1,
                "revealedMs": 2_000,
                "evidence": [{
                    "season": 1,
                    "episode": 1,
                    "startMs": 9_000
                }]
            }]
        }),
        json!({
            "claims": [{
                "kind": "event",
                "epistemic": "observed",
                "title": "揭晓早于证据",
                "summary": "揭晓时间早于支撑证据",
                "revealedSeason": 1,
                "revealedEpisode": 1,
                "revealedMs": 500,
                "evidence": [{
                    "season": 1,
                    "episode": 1,
                    "startMs": 2_000
                }]
            }]
        }),
    ] {
        let res = chat.call(
            "dawnsight_record_story_memory",
            invalid_args,
            "record_story_invalid",
            &mut log,
        );
        assert!(is_tool_error(&res), "expected invalid write failure: {res}");
        let msg = res["content"][0]["text"].as_str().unwrap_or("");
        assert!(!msg.is_empty());
        assert!(!msg.contains("Fixture.Show"));
        assert!(!msg.contains("sqlite"));
        assert!(!msg.contains("serde"));
    }

    // Verify SQLite directly: still exactly 3 claims (1 seeded + 1 recorded + 1 partial-batch valid, zero dirty writes).
    let db = Database::open(&fixture.database_path).expect("reopen db");
    let db_state = db
        .repository()
        .query_story_memory(
            "tmdb:tv:1",
            &dawnsight_library::StoryQueryParams {
                query: None,
                entity_names: vec![],
                kinds: vec![],
                scope: dawnsight_library::StorySpoilerScope::FullSeries,
                limit: 20,
            },
        )
        .expect("direct sqlite verification");
    assert_eq!(db_state.claims.len(), 3);

    // 7. Unauthorized profiles cannot list or call either story tool.
    for profile in ["subtitle-workshop", "no-tools"] {
        let mut denied = McpDriver::spawn_with_profile(&fixture, &mut log, profile);
        let denied_list = denied.initialize(&mut log);
        let denied_names: Vec<&str> = denied_list["result"]["tools"]
            .as_array()
            .expect("denied tools")
            .iter()
            .filter_map(|tool| tool["name"].as_str())
            .collect();
        assert!(!denied_names.contains(&"dawnsight_query_story"));
        assert!(!denied_names.contains(&"dawnsight_record_story_memory"));
        assert!(is_tool_error(&denied.call(
            "dawnsight_query_story",
            json!({}),
            "story_query_denied",
            &mut log,
        )));
        assert!(is_tool_error(&denied.call(
            "dawnsight_record_story_memory",
            json!({ "entities": [{ "name": "越权实体" }] }),
            "story_record_denied",
            &mut log,
        )));
    }

    log.final_status(chat.turn, "completed", None);
    assert_jsonl_contract(&log, "completed");
}

#[test]
fn chapter_agent_distills_story_memory_shared_with_spoiler_safe_chat() {
    let mut fixture = fixture("phase-c-multi-agent");
    let mut log = JsonlLog::new(
        &fixture.root,
        "phase_c_multi_agent",
        fixture.context.task_id,
        fixture.context.attempt_id,
    );

    // Seed authoritative series `tmdb:tv:1` with S01E01 + S01E02 and a chapter task scoped to S01E02.
    let (ep2_task_id, ep2_attempt_id, ep2_id) = {
        let mut db = Database::open(&fixture.database_path).expect("open db");
        let repo = db.repository();
        let series_id = repo
            .insert_series(&NewSeries::new("tmdb:tv:1", "Fixture series", "tmdb"))
            .expect("tmdb series");
        let mut ep1 = NewEpisode::new(series_id, "s01e01", "tmdb");
        ep1.season_number = Some(1);
        ep1.episode_number = Some(1);
        ep1.duration_ms = Some(12_000);
        repo.insert_episode(&ep1).expect("ep1");

        let mut ep2 = NewEpisode::new(series_id, "s01e02", "tmdb");
        ep2.season_number = Some(1);
        ep2.episode_number = Some(2);
        ep2.duration_ms = Some(12_000);
        let ep2_id = repo.insert_episode(&ep2).expect("ep2");

        let mut task = NewAgentTask::new(
            "phase-c-ep2-task",
            "chapter_segmentation",
            "chapter-agent.v1",
        );
        task.episode_id = Some(ep2_id);
        task.status = "running".to_owned();
        let task_id = repo.insert_agent_task(&task).expect("ep2 task");
        let attempt_id = repo
            .insert_agent_attempt(&NewAgentAttempt::new(
                task_id,
                1,
                "initial",
                "running",
                "chapter-agent.v1",
                1,
            ))
            .expect("ep2 attempt");

        // Pre-existing S01E01 memory (e.g. recorded earlier by main chat).
        db.record_story_memory(
            "tmdb:tv:1",
            &[],
            &[dawnsight_library::StoryClaimInput {
                kind: "fact".into(),
                epistemic: "observed".into(),
                status: "active".into(),
                subject_name: Some("固定角色".into()),
                object_name: None,
                predicate: None,
                title: "第一集线索".into(),
                summary: "固定角色在第一集雨夜决定继续调查。".into(),
                revealed_season: 1,
                revealed_episode: 1,
                revealed_ms: 2_000,
                occurred_season: Some(1),
                occurred_episode: Some(1),
                occurred_ms: Some(2_000),
                confidence: 0.9,
                source_agent: "chat".into(),
                evidence: vec![dawnsight_library::StoryEvidenceInput {
                    season: 1,
                    episode: 1,
                    start_ms: 2_000,
                    end_ms: Some(3_000),
                    quote: Some("固定字幕：固定角色决定继续调查。".into()),
                    media_type: "subtitle".into(),
                }],
            }],
        )
        .expect("seed ep1 memory");
        (task_id, attempt_id, ep2_id)
    };

    // 1. Chapter Agent runs on S01E02 (anchor.season/episode intentionally None to prove
    //    authoritative SQLite episode_id resolution + spoiler_boundary="full_media").
    let ep2_media = fixture.root.join("Fixture.Show.S01E02.mp4");
    let ep2_context = ChapterTaskContext {
        task_id: ep2_task_id,
        attempt_id: ep2_attempt_id,
        episode_id: ep2_id,
        database_path: fixture.database_path.to_string_lossy().into_owned(),
        media_path: ep2_media.to_string_lossy().into_owned(),
        duration_ms: 12_000,
        spoiler_boundary: "full_media".to_owned(),
        prompt_version: "chapter-agent.v1".to_owned(),
    };
    let mut chapter_snapshot =
        dawnsight_mcp::read_snapshot(&fixture.snapshot_path).expect("snapshot");
    chapter_snapshot.online = None;
    if let Some(anchor) = chapter_snapshot.anchor.as_mut() {
        anchor.media_path = ep2_media.to_string_lossy().into_owned();
        anchor.season = None;
        anchor.episode = None;
        anchor.position_ms = 0;
        anchor.max_spoiler_scope = Some("up_to_episode".into());
    }
    write_chapter_task_snapshot(&fixture.snapshot_path, &chapter_snapshot, &ep2_context)
        .expect("write ep2 chapter snapshot");

    let mut chapter_agent = McpDriver::spawn(&fixture, &mut log);
    let _ = chapter_agent.initialize(&mut log);

    // Chapter Agent reads prior S01E01 story memory for recap continuity.
    let prior = chapter_agent.call(
        "dawnsight_query_story",
        json!({ "scope": "up_to_episode", "includeTranscriptFallback": false }),
        "chapter_query_prior_story",
        &mut log,
    );
    assert!(!is_tool_error(&prior), "chapter query failed: {prior}");
    assert_eq!(
        text_payload(&prior)["claims"].as_array().map(Vec::len),
        Some(1)
    );

    // Chapter Agent creates outline -> evidence -> draft -> distills story memory -> finalizes.
    let outline = chapter_agent.call(
        "dawnsight_create_chapter_outline",
        json!({
            "chapters": [{
                "stableId": "ep2-ch1",
                "startMs": 0,
                "endMs": 12_000,
                "title": "第二集转折"
            }]
        }),
        "chapter_outline_ep2",
        &mut log,
    );
    assert!(!is_tool_error(&outline), "outline failed: {outline}");
    let ch_id = text_payload(&outline)["chapters"][0]["chapterId"]
        .as_i64()
        .expect("chapterId");

    let evidence = chapter_agent.call(
        "dawnsight_capture_chapter_evidence",
        json!({ "chapterId": ch_id, "timestampsMs": [4_000] }),
        "chapter_evidence_ep2",
        &mut log,
    );
    assert!(!is_tool_error(&evidence), "evidence failed: {evidence}");
    let asset_id = text_payload(&evidence)["assets"][0]["assetId"]
        .as_i64()
        .expect("assetId");

    let draft = chapter_agent.call(
        "dawnsight_update_chapter_draft",
        json!({
            "chapterId": ch_id,
            "title": "第二集转折",
            "mainline": "固定角色在第二集发现神秘信件的真正寄件人。",
            "recap": "承接第一集雨夜继续调查的决定。",
            "outlook": "寄件人的动机仍有待揭晓。",
            "highlights": ["信件寄件人线索曝光"],
            "questions": ["寄件人为何隐藏身份？"],
            "evidenceAssetIds": [asset_id],
            "draftKey": "ep2-draft-1"
        }),
        "chapter_draft_ep2",
        &mut log,
    );
    assert!(!is_tool_error(&draft), "draft failed: {draft}");

    // Chapter Agent distills S01E02 story memory (defaults revealedSeason/Episode from ep2_id = S01E02!).
    let distilled = chapter_agent.call(
        "dawnsight_record_story_memory",
        json!({
            "entities": [{
                "name": "神秘寄件人",
                "kind": "character",
                "summary": "第二集浮现的寄件人线索",
                "firstSeenSeason": 1,
                "firstSeenEpisode": 2,
                "firstSeenMs": 8_000
            }],
            "claims": [{
                "kind": "foreshadow",
                "epistemic": "observed",
                "status": "active",
                "subject": "固定角色",
                "object": "神秘寄件人",
                "title": "发现神秘信件寄件人",
                "summary": "固定角色在第二集 00:08 发现神秘信件的寄件人线索。",
                "evidence": [{
                    "season": 1,
                    "episode": 2,
                    "startMs": 8_000,
                    "quote": "信封背面有特殊印记"
                }]
            }]
        }),
        "chapter_distill_story_memory",
        &mut log,
    );
    assert!(
        !is_tool_error(&distilled),
        "chapter distill failed: {distilled}"
    );
    assert_eq!(text_payload(&distilled)["claimsUpserted"], json!(1));

    // Chapter Agent cannot write beyond S01E02 (S01E03 rejected).
    let future_err = chapter_agent.call(
        "dawnsight_record_story_memory",
        json!({
            "claims": [{
                "kind": "reveal",
                "epistemic": "inferred",
                "title": "第三集越界写入",
                "summary": "不应允许",
                "revealedSeason": 1,
                "revealedEpisode": 3,
                "revealedMs": 0
            }]
        }),
        "chapter_future_write_rejected",
        &mut log,
    );
    assert!(is_tool_error(&future_err));

    let finalized = chapter_agent.call(
        "dawnsight_finalize_chapter_task",
        json!({}),
        "chapter_finalize_ep2",
        &mut log,
    );
    assert!(!is_tool_error(&finalized), "finalize failed: {finalized}");

    // 2. Separate Main Chat process at S01E01 2_000ms: MUST NOT see Chapter Agent's S01E02
    //    claims or chapters (hard spoiler isolation across agents!).
    let chat_snapshot_path = fixture.root.join(".dawnsight").join("agent-context.json");
    fixture.snapshot_path = chat_snapshot_path.clone();
    let mut chat_snapshot = DawnsightMcpSnapshot {
        anchor: Some(PromptAnchor {
            media_path: fixture
                .root
                .join("Fixture.Show.S01E01.mp4")
                .to_string_lossy()
                .into_owned(),
            media_title: Some("Fixture S01E01".into()),
            library_root: Some(fixture.root.to_string_lossy().into_owned()),
            group_key: Some(FIXTURE_GROUP_KEY.into()),
            season: Some(1),
            episode: Some(1),
            position_ms: 2_000,
            duration_ms: Some(12_000),
            sent_at_ms: 2,
            subtitle_choice_id: None,
            transcript_window_radius_sec: None,
            evidence: Default::default(),
            max_spoiler_scope: None,
        }),
        ..DawnsightMcpSnapshot::empty()
    };
    dawnsight_mcp::write_snapshot(&chat_snapshot_path, &chat_snapshot).expect("chat ep1 snapshot");

    let mut chat = McpDriver::spawn(&fixture, &mut log);
    let _ = chat.initialize(&mut log);

    let chat_ep1 = chat.call(
        "dawnsight_query_story",
        json!({ "includeTranscriptFallback": false }),
        "chat_ep1_query_story",
        &mut log,
    );
    assert!(!is_tool_error(&chat_ep1), "chat ep1 query: {chat_ep1}");
    let ep1_payload = text_payload(&chat_ep1);
    assert_eq!(ep1_payload["claims"].as_array().map(Vec::len), Some(1));
    assert_eq!(ep1_payload["chapters"].as_array().map(Vec::len), Some(0));
    assert_eq!(ep1_payload["coverage"]["analyzedChapterEpisodes"], json!(0));
    assert!(!ep1_payload.to_string().contains("神秘寄件人"));
    assert!(!ep1_payload.to_string().contains("第二集转折"));

    // 3. Main Chat advances to S01E02 10_000ms: immediately reuses BOTH the Chapter Agent's
    //    published chapter summary AND distilled story memory (`sourceAgent == "chapter"`).
    if let Some(anchor) = chat_snapshot.anchor.as_mut() {
        anchor.media_path = ep2_media.to_string_lossy().into_owned();
        anchor.episode = Some(2);
        anchor.position_ms = 10_000;
    }
    dawnsight_mcp::write_snapshot(&chat_snapshot_path, &chat_snapshot).expect("chat ep2 snapshot");

    let chat_ep2 = chat.call(
        "dawnsight_query_story",
        json!({ "includeTranscriptFallback": false }),
        "chat_ep2_query_story",
        &mut log,
    );
    assert!(!is_tool_error(&chat_ep2), "chat ep2 query: {chat_ep2}");
    let ep2_payload = text_payload(&chat_ep2);
    assert_eq!(ep2_payload["claims"].as_array().map(Vec::len), Some(2));
    assert!(ep2_payload["claims"].as_array().is_some_and(|claims| claims
        .iter()
        .any(
            |c| c["sourceAgent"] == json!("chapter") && c["title"] == json!("发现神秘信件寄件人")
        )));
    assert_eq!(ep2_payload["chapters"].as_array().map(Vec::len), Some(1));
    assert_eq!(ep2_payload["chapters"][0]["title"], json!("第二集转折"));
    assert_eq!(ep2_payload["coverage"]["analyzedChapterEpisodes"], json!(1));

    log.final_status(chat.turn, "completed", None);
    assert_jsonl_contract(&log, "completed");
}

#[test]
fn watched_tools_are_turn_scoped_read_only_and_revocable() {
    use dawnsight_core::tool_contract::{
        TOOL_EPISODE_TRANSCRIPT, TOOL_SEARCH_WATCHED as SEARCH, TOOL_WATCHED_CONTEXT as CONTEXT,
    };
    let f = fixture("watched");
    let mut log = JsonlLog::new(&f.root, "watched", f.context.task_id, f.context.attempt_id);
    let mut chat = McpDriver::spawn(&f, &mut log);
    let normal = chat.initialize(&mut log);
    for name in [SEARCH, CONTEXT] {
        assert!(!normal.to_string().contains(name));
        assert!(is_tool_error(&chat.call(
            name,
            json!({}),
            "outside",
            &mut log
        )));
    }
    drop(chat);
    // The default fixture constrains chat to a chapter task. Plain chat must
    // reject even a well-formed request with the new search option.
    use_chat_snapshot(&f);
    let mut chat = McpDriver::spawn(&f, &mut log);
    let normal = chat.initialize(&mut log);
    assert!(!normal.to_string().contains(SEARCH));
    let denied = chat.call(
        SEARCH,
        json!({"query":"ticket","contextLines":2}),
        "outside",
        &mut log,
    );
    assert!(is_tool_error(&denied));
    assert_eq!(denied["content"][0]["text"], "该工具未对当前任务开放");
    drop(chat);
    let mut driver = McpDriver::spawn_with_profile(&f, &mut log, "watched");
    let list = driver.initialize(&mut log);
    let tools = list["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 2);
    assert_eq!(tools[0]["name"], SEARCH);
    assert_eq!(tools[1]["name"], CONTEXT);
    let schema = &tools[0]["inputSchema"]["properties"]["contextLines"];
    assert_eq!(schema["type"], "integer");
    assert_eq!(schema["minimum"], 0);
    assert_eq!(schema["maximum"], 2);
    assert_eq!(schema["default"], 0);
    assert!(tools
        .iter()
        .all(|t| t["annotations"]["readOnlyHint"] == true));
    assert!(is_tool_error(&driver.call(
        SEARCH,
        json!({}),
        "wrong_snapshot",
        &mut log
    )));
    let line = |episode, span, key: &str, quote: &str| json!({"span":span,"cue":{"season":1,"episode":episode,"ref":key,"quote":quote,"afterAnchor":false}});
    let data=json!({"lines":[line(1,1,"a","Ticket"),line(1,2,"b","Ticket B"),line(1,2,"c","Drawer"),line(2,2,"d","Ticket D")]}).to_string();
    fs::write(&f.snapshot_path, &data).unwrap();
    let database = fs::read(&f.database_path).unwrap();
    let mut call = |tool: &str, args| driver.call(tool, args, "lookup", &mut log);
    let page = text_payload(&call(SEARCH, json!({"query":"ticket","limit":1})));
    assert_eq!(page["cues"][0]["ref"], "a");
    assert_eq!(page["total"], 3);
    assert_eq!(page["nextOffset"], 1);
    assert!(page["cues"][0].get("before").is_none());
    assert!(page["cues"][0].get("after").is_none());
    assert_eq!(
        text_payload(&call(
            SEARCH,
            json!({"query":"ticket","limit":1,"contextLines":0})
        )),
        page
    );
    let next = text_payload(&call(
        SEARCH,
        json!({"query":"ticket","season":1,"episode":1,"offset":page["nextOffset"]}),
    ));
    assert_eq!(next["cues"].as_array().unwrap().len(), 1);
    assert_eq!(next["total"], 2);
    assert!(next["nextOffset"].is_null());
    let around = text_payload(&call(
        CONTEXT,
        json!({"ref":next["cues"][0]["ref"],"radius":6}),
    ));
    assert_eq!(around["cues"].as_array().unwrap().len(), 2);
    assert_eq!(around["cues"][1]["quote"], "Drawer");
    assert!(!around.to_string().contains("span"));
    // A is in a different watched interval. D is in another episode with
    // the same span number. Neither may appear beside B, even without filters.
    let expanded = text_payload(&call(
        SEARCH,
        json!({"query":"ticket","limit":1,"offset":1,"contextLines":2}),
    ));
    let mut hit = next["cues"][0].clone();
    hit["before"] = json!([]);
    hit["after"] = json!([around["cues"][1]]);
    assert_eq!(expanded, json!({"cues":[hit],"total":3,"nextOffset":2}));
    for (tool, args) in [
        (TOOL_EPISODE_TRANSCRIPT, json!({})),
        (CONTEXT, json!({"ref":"foreign"})),
        (CONTEXT, json!({"ref":"a","radius":7})),
        (SEARCH, json!({"limit":25})),
        (SEARCH, json!({"mediaPath":"/private"})),
        (SEARCH, json!({"query":"x".repeat(121)})),
        (SEARCH, json!({"contextLines":1})),
        (SEARCH, json!({"query":"  ","contextLines":2})),
        (SEARCH, json!({"query":"ticket","contextLines":-1})),
        (SEARCH, json!({"query":"ticket","contextLines":3})),
        (SEARCH, json!({"query":"ticket","contextLines":1.5})),
        (SEARCH, json!({"query":"ticket","contextLines":"1"})),
        (SEARCH, json!({"query":"ticket","contextLines":null})),
    ] {
        let error = call(tool, args);
        assert!(is_tool_error(&error));
        assert!(!error.to_string().contains("/private"));
        if tool == SEARCH {
            assert_eq!(error["content"][0]["text"], "已看台词查询参数无效");
        }
    }
    assert_eq!(fs::read_to_string(&f.snapshot_path).unwrap(), data);
    assert_eq!(fs::read(&f.database_path).unwrap(), database);
    fs::remove_file(&f.snapshot_path).unwrap();
    for name in [SEARCH, CONTEXT] {
        assert!(is_tool_error(&call(name, json!({"ref":"a"}))));
    }
    let expired = call(SEARCH, json!({"query":"ticket","contextLines":1}));
    assert!(is_tool_error(&expired));
    assert_eq!(expired["content"][0]["text"], "本次已看台词查询已失效");
    assert!(!f.snapshot_path.exists());
    log.final_status(driver.turn, "completed", None);
    assert_jsonl_contract(&log, "completed");
    for path in [log.path, f.root.join("dawnsight-mcp-diagnostic.log")] {
        let events = fs::read_to_string(path).unwrap();
        for marker in [
            "ticket",
            "Ticket B",
            "Drawer",
            "/private",
            "Fixture.Show",
            "stderr",
        ] {
            assert!(!events.contains(marker));
        }
        assert!(!events.contains(f.root.to_string_lossy().as_ref()));
    }
}

#[test]
fn watched_search_includes_the_same_usable_neighbors_as_a_second_context_call() {
    use dawnsight_core::tool_contract::{
        TOOL_SEARCH_WATCHED as SEARCH, TOOL_WATCHED_CONTEXT as CONTEXT,
    };
    let f = fixture("watched-neighbors");
    let mut log = JsonlLog::new(
        &f.root,
        "watched-neighbors",
        f.context.task_id,
        f.context.attempt_id,
    );
    let lines: Vec<_> = ["One", "Two", "Target", "Four", "Five"]
        .iter()
        .enumerate()
        .map(|(i, quote)| {
            json!({"span":1,"cue":{
                "season":1,"episode":2,"ref":format!("cue-{i}"),"quote":quote,"afterAnchor":i>2
            }})
        })
        .collect();
    let data = json!({"lines":lines}).to_string();
    fs::write(&f.snapshot_path, &data).unwrap();
    let mut driver = McpDriver::spawn_with_profile(&f, &mut log, "watched-visual");
    driver.modern = false;
    let list = driver.initialize(&mut log);
    assert!(list["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .any(|tool| {
            tool["name"] == SEARCH
                && tool["inputSchema"]["properties"]["contextLines"]["maximum"] == 2
        }));
    let mut lookup = |tool, args| text_payload(&driver.call(tool, args, "lookup", &mut log));
    let mut expected = lookup(SEARCH, json!({"query":"target","season":1,"episode":2}));
    let around = lookup(
        CONTEXT,
        json!({"ref":expected["cues"][0]["ref"],"radius":2}),
    );
    let cues = around["cues"].as_array().unwrap();
    assert_eq!(cues.len(), 5);
    assert_eq!(expected["cues"][0], cues[2]);
    assert_eq!(
        lookup(
            SEARCH,
            json!({"query":"target","contextLines":2,"offset":1})
        ),
        json!({"cues":[],"total":1,"nextOffset":null})
    );
    for radius in [1, 2] {
        expected["cues"][0]["before"] = json!(&cues[2 - radius..2]);
        expected["cues"][0]["after"] = json!(&cues[3..3 + radius]);
        let combined = lookup(
            SEARCH,
            json!({"query":"target","season":1,"episode":2,"contextLines":radius}),
        );
        assert_eq!(combined, expected);
        let neighbor = &combined["cues"][0]["after"][0];
        assert_eq!(neighbor["afterAnchor"], true);
        let by_ref = lookup(CONTEXT, json!({"ref":neighbor["ref"],"radius":0}));
        assert_eq!(by_ref, json!({"cues":[neighbor]}));
    }
    assert_eq!(fs::read_to_string(&f.snapshot_path).unwrap(), data);
    log.final_status(driver.turn, "completed", None);
    assert_jsonl_contract(&log, "completed");
}

#[test]
fn story_corrections_reject_agent_evidence_and_retire_only_from_retrieval() {
    use dawnsight_core::tool_contract::{
        TOOL_QUERY_STORY as QUERY, TOOL_RECORD_STORY_MEMORY as WRITE,
    };
    use dawnsight_library::{StorySpoilerScope, UserStoryClaimUpdate};
    let f = fixture("story-corrections");
    let mut log = JsonlLog::new(
        &f.root,
        "corrections",
        f.context.task_id,
        f.context.attempt_id,
    );
    let mut snapshot = dawnsight_mcp::read_snapshot(&f.snapshot_path).unwrap();
    snapshot.online = None;
    dawnsight_mcp::write_snapshot(&f.snapshot_path, &snapshot).unwrap();
    let mut chat = McpDriver::spawn(&f, &mut log);
    let listed = chat.initialize(&mut log);
    for tool in [QUERY, WRITE] {
        assert!(listed["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|t| t["name"] == tool));
    }
    let claim = |start: u64| {
        json!({
            "kind":"event","epistemic":"observed","title":"车票","summary":"模型旧说法",
            "revealedMs":1500, "occurredSeason":1,"occurredEpisode":2,"occurredMs":12000,
            "evidence":[{"season":1,"episode":1,"startMs":start,"endMs":1500,"mediaType":"video"}]
        })
    };
    let saved = chat.call(
        WRITE,
        json!({
            "entities":[{"name":"乘客"},{"name":"越界","firstSeenEpisode":2}],
            "claims":[claim(1000)]
        }),
        "seed",
        &mut log,
    );
    assert_eq!(text_payload(&saved)["evidenceAdded"], 1);
    let query = json!({"query":"车票","includeTranscriptFallback":false});
    let before = text_payload(&chat.call(QUERY, query.clone(), "read", &mut log));
    assert_eq!(before["claims"][0]["evidenceUse"], "observed");
    assert!(before["claims"][0]["occurred"].is_null());
    let mut db = Database::open(&f.database_path).unwrap();
    let series = "tmdb:tv:1";
    let archive = |db: &Database| {
        db.repository()
            .load_story_archive(series, StorySpoilerScope::FullSeries)
            .unwrap()
    };
    let initial = archive(&db);
    assert!(initial
        .entities
        .iter()
        .any(|e| e.display_name == "乘客" && e.first_seen_ms == Some(2000)));
    assert!(!initial.entities.iter().any(|e| e.display_name == "越界"));
    let id = initial.claims[0].id;
    let update = |status: &str| UserStoryClaimUpdate {
        title: "车票".into(),
        summary: "已校对的说法".into(),
        status: status.into(),
        predicate: None,
    };
    db.user_update_story_claim(series, id, &update("confirmed"))
        .unwrap();
    let corrected = archive(&db);
    let rejected = chat.call(WRITE, json!({"claims":[claim(1250)]}), "locked", &mut log);
    assert!(is_tool_error(&rejected));
    assert!(!rejected.to_string().contains("已校对的说法"));
    assert_eq!(archive(&db), corrected);
    let mixed = text_payload(&chat.call(
        WRITE,
        json!({"claims":[
            claim(1300),
            {"kind":"fact","epistemic":"inferred","title":"另一个问题","summary":"尚需核实"},
            {"kind":"fact","epistemic":"inferred","status":"confirmed","title":"自我确认","summary":"无法证明"}
        ]}),
        "partial",
        &mut log,
    ));
    assert_eq!(mixed["acceptedCount"], 1);
    assert_eq!(mixed["rejectedCount"], 2);
    assert_eq!(mixed["claimsUpserted"], 1);
    assert_eq!(mixed["evidenceAdded"], 0);
    assert_eq!(mixed["claimResults"][0]["status"], "rejected");
    let visible = text_payload(&chat.call(QUERY, query.clone(), "corrected", &mut log));
    let row = &visible["claims"][0];
    assert_eq!(row["sourceAgent"], "user");
    assert_eq!(row["evidenceUse"], "user_confirmed");
    assert_eq!(row["summary"], "已校对的说法");
    assert_eq!(row["evidence"].as_array().unwrap().len(), 1);
    assert_eq!(row["evidence"][0]["startMs"], 1000);
    db.user_update_story_claim(series, id, &update("disputed"))
        .unwrap();
    let disputed = text_payload(&chat.call(QUERY, query.clone(), "dispute", &mut log));
    assert_eq!(disputed["claims"][0]["evidenceUse"], "disputed");
    db.user_update_story_claim(series, id, &update("superseded"))
        .unwrap();
    let retired = text_payload(&chat.call(QUERY, query, "retire", &mut log));
    assert_eq!(retired["claims"], json!([]));
    assert!(!retired.to_string().contains("已校对的说法"));
    assert!(archive(&db).claims.iter().any(|c| c.id == id
        && c.status == "superseded"
        && c.evidence == corrected.claims[0].evidence));
    log.final_status(chat.turn, "completed", None);
    assert_jsonl_contract(&log, "completed");
}

#[test]
fn watched_frame_requires_visual_scope_live_reference_and_host_response() {
    use dawnsight_core::tool_contract::TOOL_WATCHED_FRAME as FRAME;
    use dawnsight_mcp::replay::FrameInbox;
    let f = fixture("watched-frame");
    let mut log = JsonlLog::new(
        &f.root,
        "watched-frame",
        f.context.task_id,
        f.context.attempt_id,
    );
    let catalog=json!({"lines":[{"span":1,"cue":{"season":1,"episode":1,"ref":"a","quote":"Ticket","afterAnchor":false}}]}).to_string();
    fs::write(&f.snapshot_path, &catalog).unwrap();
    for profile in ["watched", "chat", "subtitle-workshop"] {
        let mut driver = McpDriver::spawn_with_profile(&f, &mut log, profile);
        if profile != "watched" {
            dawnsight_mcp::write_snapshot(
                &f.snapshot_path,
                &dawnsight_mcp::DawnsightMcpSnapshot::empty(),
            )
            .unwrap();
        }
        let list = driver.initialize(&mut log);
        assert!(!list.to_string().contains(FRAME));
        assert!(is_tool_error(&driver.call(
            FRAME,
            json!({"ref":"a"}),
            "outside",
            &mut log
        )));
    }
    fs::write(&f.snapshot_path, &catalog).unwrap();
    let mut driver = McpDriver::spawn_with_profile(&f, &mut log, "watched-visual");
    let list = driver.initialize(&mut log);
    let tools = list["result"]["tools"].as_array().unwrap();
    assert_eq!(tools.len(), 3);
    assert_eq!(tools[2]["name"], FRAME);
    assert_eq!(tools[2]["annotations"]["readOnlyHint"], true);
    for args in [
        json!({}),
        json!({"ref":"other"}),
        json!({"ref":"a","startMs":1000}),
        json!({"ref":"a","position":"future"}),
        json!({"ref":"a","path":"/private"}),
    ] {
        let result = driver.call(FRAME, args, "invalid", &mut log);
        assert!(is_tool_error(&result));
        assert!(!result.to_string().contains("/private"));
    }
    // Cancel after the host has received the ask but before it returns bytes.
    // The decoder must observe the cancellation and publish no stale JPEG.
    let mut inbox = FrameInbox::default();
    let ask = json!({"jsonrpc":"2.0","id":"watched-frame","method":"tools/call","params":{
        "_meta":{"io.modelcontextprotocol/protocolVersion":"2026-07-28","io.modelcontextprotocol/clientCapabilities":{}},
        "name":FRAME,"arguments":{"ref":"a"}
    }});
    writeln!(driver.stdin, "{ask}").unwrap();
    driver.stdin.flush().unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut observed = false;
    while !observed {
        assert!(Instant::now() < deadline, "watched frame did not start");
        inbox
            .poll_cancellable(&f.snapshot_path, |_, cancelled| {
                assert!(!cancelled());
                driver.notify(
                    "notifications/cancelled",
                    json!({"requestId":"watched-frame"}),
                    "cancel",
                    &mut log,
                );
                while !cancelled() {
                    assert!(Instant::now() < deadline, "host missed cancellation");
                    std::thread::sleep(Duration::from_millis(5));
                }
                observed = true;
                Some(vec![255, 216, 255, 217])
            })
            .unwrap();
        std::thread::sleep(Duration::from_millis(5));
    }
    for entry in f.snapshot_path.parent().unwrap().read_dir().unwrap() {
        let name = entry.unwrap().file_name();
        assert!(["ask-", "answer-", "writing-", "replying-"]
            .iter()
            .all(|prefix| !name.to_string_lossy().starts_with(prefix)));
    }
    // A request that reached the host still counts against the turn budget.
    for i in 1..7 {
        let output = std::thread::scope(|s| {
            let call = s.spawn(|| {
                driver.call(
                    FRAME,
                    json!({"ref":"a","position":"early"}),
                    "read",
                    &mut log,
                )
            });
            while !call.is_finished() {
                inbox
                    .poll(&f.snapshot_path, |q| {
                        assert_eq!(q.reference(), "a");
                        if i == 1 {
                            None
                        } else {
                            Some(vec![255, 216, 255, 217])
                        }
                    })
                    .unwrap();
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            call.join().unwrap()
        });
        if i == 1 || i == 6 {
            assert!(is_tool_error(&output));
            continue;
        }
        assert_eq!(text_payload(&output), json!({"ref":"a","position":"early"}));
        let image = &output["content"][1];
        assert_eq!(image["type"], "image");
        assert_eq!(image["mimeType"], "image/jpeg");
        assert_eq!(image["data"], "/9j/2Q==");
    }
    assert_eq!(fs::read_to_string(&f.snapshot_path).unwrap(), catalog);
    fs::remove_file(&f.snapshot_path).unwrap();
    assert!(is_tool_error(&driver.call(
        FRAME,
        json!({"ref":"a"}),
        "expired",
        &mut log
    )));
    log.final_status(driver.turn, "completed", None);
    assert_jsonl_contract(&log, "completed");
}

#[test]
fn chat_display_guides_are_optional_read_only_and_scoped_on_both_protocols() {
    use dawnsight_core::prompt_contract::CHAPTER_RECAP_SKELETON;
    use dawnsight_core::tool_contract::TOOL_DISPLAY_GUIDE as GUIDE;

    let f = fixture("display-guide");
    use_chat_snapshot(&f);
    let mut log = JsonlLog::new(
        &f.root,
        "display_guide",
        f.context.task_id,
        f.context.attempt_id,
    );
    let database = fs::read(&f.database_path).unwrap();
    let media_snapshot = fs::read(&f.snapshot_path).unwrap();
    let mut turns = 0;
    for modern in [true, false] {
        let mut chat = McpDriver::spawn(&f, &mut log);
        chat.modern = modern;
        let catalog = chat.initialize(&mut log);
        let tool = catalog["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .find(|tool| tool["name"] == GUIDE)
            .expect("chat display guide");
        assert_eq!(tool["annotations"]["readOnlyHint"], true);
        let schema = &tool["inputSchema"];
        assert_eq!(schema["required"], json!(["kind"]));
        assert_eq!(schema["additionalProperties"], false);
        assert_eq!(schema["properties"]["kind"]["type"], "string");
        assert_eq!(
            schema["properties"]["kind"]["enum"],
            json!(["cards", "replay", "chapter_recap"])
        );

        // No media must be required, and the guide must never expose cues or
        // playback state when the user later opens a video.
        let mut read = |kind: &str| {
            let result = chat.call(GUIDE, json!({"kind":kind}), "guide", &mut log);
            assert_eq!(result["isError"], false);
            assert_eq!(result["content"].as_array().unwrap().len(), 1);
            let payload = text_payload(&result);
            assert_eq!(payload["kind"], kind);
            assert_eq!(payload.as_object().unwrap().len(), 2);
            payload["instructions"].as_str().unwrap().to_owned()
        };
        let cards = read("cards");
        assert!(cards.contains("gen-ui") && cards.contains("Timeline"));
        assert!(!cards.contains(CHAPTER_RECAP_SKELETON));
        let replay = read("replay");
        for key in ["VideoMoment", "FrameStrip", "sourceRef", "quote", "startMs"] {
            assert!(replay.contains(key), "missing replay field {key}");
        }
        let recap = read("chapter_recap");
        assert!(recap.contains(CHAPTER_RECAP_SKELETON));
        assert!(fs::read(&f.snapshot_path).unwrap() == media_snapshot);
        dawnsight_mcp::write_snapshot(&f.snapshot_path, &DawnsightMcpSnapshot::empty()).unwrap();
        let empty_snapshot = fs::read(&f.snapshot_path).unwrap();
        assert_eq!(read("cards"), cards);
        assert_eq!(read("replay"), replay);
        assert_eq!(read("chapter_recap"), recap);

        for args in [
            json!({}),
            json!({"kind":""}),
            json!({"kind":"cards "}),
            json!({"kind":"unknown"}),
            json!({"kind":null}),
            json!({"kind":["cards"]}),
            json!({"kind":"replay","mediaPath":"/private/guide-test"}),
        ] {
            let rejected = chat.call(GUIDE, args, "invalid", &mut log);
            assert!(is_tool_error(&rejected));
            assert_eq!(rejected["content"][0]["text"], "请选择有效的展示说明类型");
        }
        assert_eq!(fs::read(&f.snapshot_path).unwrap(), empty_snapshot);
        turns += chat.turn;
        drop(chat);
        fs::write(&f.snapshot_path, &media_snapshot).unwrap();

        for profile in [
            "chapter",
            "subtitle-workshop",
            "watched",
            "watched-visual",
            "metadata-resolver",
            "no-tools",
        ] {
            let mut driver = McpDriver::spawn_with_profile(&f, &mut log, profile);
            driver.modern = modern;
            let list = driver.initialize(&mut log);
            assert!(!list.to_string().contains(GUIDE));
            let denied = driver.call(GUIDE, json!({"kind":"cards"}), "denied", &mut log);
            assert!(is_tool_error(&denied));
            assert_eq!(denied["content"][0]["text"], "该工具未对当前任务开放");
            turns += driver.turn;
        }
        assert!(fs::read(&f.snapshot_path).unwrap() == media_snapshot);
        assert!(fs::read(&f.database_path).unwrap() == database);
        assert!(!f.root.join(".dawnsight/mcp-control.json").exists());
    }
    log.final_status(turns, "completed", None);
    assert_jsonl_contract(&log, "completed");
    for path in [log.path, f.root.join("dawnsight-mcp-diagnostic.log")] {
        let events = fs::read_to_string(path).unwrap();
        for marker in [
            "Fixture.Show",
            "固定字幕",
            "/private/guide-test",
            "FrameStrip",
        ] {
            assert!(!events.contains(marker));
        }
        assert!(!events.contains(f.root.to_string_lossy().as_ref()));
    }
}

#[test]
fn host_display_flag_only_omits_duplicate_chat_guidance() {
    let fixture = fixture("host-display");
    let mut log = JsonlLog::new(
        &fixture.root,
        "host_display",
        fixture.context.task_id,
        fixture.context.attempt_id,
    );
    let mut requests = 0;
    let mut probe = |modern, flag: Option<&str>| {
        let mut driver = McpDriver::spawn_configured(&fixture, &mut log, "chat", false, true, flag);
        driver.modern = modern;
        let info = if modern {
            driver.request("server/discover", json!({}), "discover", None, &mut log)
        } else {
            let init = driver.request(
                "initialize",
                json!({"protocolVersion":"2025-11-25","capabilities":{},
                    "clientInfo":{"name":"fixture","version":"1"}}),
                "initialize",
                None,
                &mut log,
            );
            driver.notify(
                "notifications/initialized",
                json!({}),
                "initialized",
                &mut log,
            );
            init
        };
        let instructions = info["result"]["instructions"]
            .as_str()
            .expect("instructions");
        let listed = driver.request("tools/list", json!({}), "tools_list", None, &mut log);
        let transcript = driver.call(
            "dawnsight_get_transcript_window",
            json!({}),
            "read",
            &mut log,
        );
        assert!(!is_tool_error(&transcript));
        requests += driver.turn;
        (
            instructions.to_owned(),
            listed["result"]["tools"].clone(),
            text_payload(&transcript),
        )
    };

    // A legacy launcher can still designate a scoped chapter job as "chat".
    let chapter = probe(true, None);
    assert!(chapter.0.contains("dawnsight_finalize_chapter_task"));
    assert_eq!(probe(true, Some("1")), chapter);
    use_chat_snapshot(&fixture);
    let mut chat = probe(false, None);
    assert_eq!(probe(true, Some("0")), chat);
    assert!(chat.0.contains("dawnsight_get_display_guide"));
    for marker in [
        "回答先用一句话",
        "默认在正文中",
        "gen-ui",
        "VideoMoment",
        dawnsight_core::prompt_contract::CHAPTER_RECAP_SKELETON,
    ] {
        assert!(!chat.0.contains(marker), "display template in discovery");
    }
    let hint = dawnsight_mcp::CHAT_GENUI_GUIDANCE;
    assert_eq!(chat.0.matches(hint).count(), 1);
    chat.0 = chat.0.replace(hint, "");
    for modern in [true, false] {
        assert_eq!(probe(modern, Some("1")), chat);
    }
    log.final_status(requests, "completed", None);
    assert_jsonl_contract(&log, "completed");
}

#[test]
fn chat_presets_bound_cached_search_and_future_episodes_per_turn() {
    use dawnsight_mcp::ChatSpoilerPreset::*;
    let f = fixture("spoiler-presets");
    let mut log = JsonlLog::new(
        &f.root,
        "spoiler_presets",
        f.context.task_id,
        f.context.attempt_id,
    );
    let sidecar = Path::new(&f.context.media_path).with_extension("srt");
    fs::write(
        &sidecar,
        concat!(
            "1\n00:00:01,000 --> 00:00:02,000\nline one\n\n",
            "2\n00:00:31,000 --> 00:00:32,000\nline two\n\n",
            "3\n00:04:01,000 --> 00:04:02,000\nline three\n\n",
            "4\n00:10:01,000 --> 00:10:02,000\nline four\n\n",
            "5\n00:10:02,000 --> 00:10:02,001\nline five\n",
        ),
    )
    .unwrap();
    publish_chat_turn(&f, 0, |_| {});
    let mut chat = McpDriver::spawn(&f, &mut log);
    let list = chat.initialize(&mut log);
    let playback = "dawnsight_get_playback_context";
    let search = "dawnsight_search_transcript";
    let index = "dawnsight_get_episode_index";
    let window = "dawnsight_get_transcript_window";
    let library = "dawnsight_get_library_context";
    for name in [playback, search, index, window, library] {
        assert!(list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["name"] == name));
    }
    // Narrow again on the very same process and cached track.
    for (i, (preset, cutoff, count, episodes)) in [
        (Standard, 242_000, 3, 1),
        (Relaxed, 602_000, 4, 1),
        (Series, 900_000, 5, 2),
        (Episode, 900_000, 5, 1),
        (Strict, 32_000, 2, 1),
        (NoPreview, 2_000, 1, 1),
    ]
    .into_iter()
    .enumerate()
    {
        publish_chat_turn(&f, i as u32 + 1, |a| {
            a.duration_ms = Some(900_000);
            a.subtitle_choice_id = Some(format!("sidecar:{}", sidecar.display()));
            a.apply_chat_spoiler_preset(preset);
        });
        let ctx = text_payload(&chat.call(playback, json!({}), "preset_context", &mut log));
        assert_eq!(ctx["previewThroughMs"], cutoff);
        assert_eq!(ctx["clipThroughMs"], 2000);
        let page =
            text_payload(&chat.call(search, json!({"query": "line"}), "preset_search", &mut log));
        assert_eq!(page["totalMatches"], count);
        let visible = text_payload(&chat.call(index, json!({}), "preset_index", &mut log));
        assert_eq!(visible["episodes"].as_array().unwrap().len(), episodes);
        let metadata = text_payload(&chat.call(library, json!({}), "preset_metadata", &mut log));
        assert_eq!(metadata["series"]["synopsis"].is_string(), preset == Series);
        assert_eq!(
            metadata["episode"]["overview"].is_string(),
            matches!(preset, Episode | Series)
        );
        if preset != Series {
            assert!(metadata["merged"].is_null());
        }
        if cutoff < 900_000 {
            let denied = chat.call(
                window,
                json!({"centerMs":cutoff + 1, "spoilerPreset":"series"}),
                "preset_denied",
                &mut log,
            );
            assert!(is_tool_error(&denied));
        }
    }
    log.final_status(chat.turn, "completed", None);
    assert_jsonl_contract(&log, "completed");
}

#[test]
fn chat_preview_ceiling_precedes_search_context_paging_and_frame_decode() {
    let f = fixture("preview-ceiling");
    let mut log = JsonlLog::new(
        &f.root,
        "preview_ceiling",
        f.context.task_id,
        f.context.attempt_id,
    );
    let sidecar = Path::new(&f.context.media_path).with_extension("srt");
    fs::write(&sidecar, "1\n00:04:00,000 --> 00:04:01,500\nallowed needle\n\n2\n00:04:01,400 --> 00:04:01,700\nhidden needle\n\n3\n00:04:03,000 --> 00:04:04,000\nhidden neighbor\n").unwrap();
    publish_chat_turn(&f, 1, |a| {
        a.position_ms = 2000;
        a.duration_ms = Some(600_000);
        a.max_spoiler_scope = None;
        a.subtitle_choice_id = Some(format!("sidecar:{}", sidecar.display()));
        a.evidence = dawnsight_mcp::EvidenceScope::new(None, 500, None);
    });
    let mut chat = McpDriver::spawn(&f, &mut log);
    let list = chat.initialize(&mut log);
    let window = "dawnsight_get_transcript_window";
    let search = "dawnsight_search_transcript";
    let chapter = "dawnsight_collect_chapter_evidence";
    let stills = "dawnsight_capture_frames";
    let playback = "dawnsight_get_playback_context";
    for name in [window, search, chapter, stills, playback] {
        assert!(list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v["name"] == name));
    }
    let context = text_payload(&chat.call(playback, json!({}), "context", &mut log));
    assert_eq!(context["anchor"]["positionMs"], 2000);
    assert_eq!(context["previewThroughMs"], 242_000);
    assert_eq!(context["clipThroughMs"], 2000);
    for _ in 0..2 {
        let page = text_payload(&chat.call(
            search,
            json!({"query":"needle","limit":1,"contextLines":2}),
            "search",
            &mut log,
        ));
        assert_eq!(page["totalMatches"], 1);
        assert_eq!(page["matches"][0]["hit"]["afterFocus"], true);
        assert!(page["nextOffset"].is_null());
        assert!(!page.to_string().contains("hidden"));
    }
    let near = text_payload(&chat.call(window, json!({"centerMs":241900}), "window", &mut log));
    assert_eq!(near["lines"][0]["afterFocus"], true);
    assert!(near.to_string().contains("allowed"));
    assert!(!near.to_string().contains("hidden"));
    let bounded = text_payload(&chat.call(
        chapter,
        json!({"startMs":0,"endMs":500000,"throughMs":500000}),
        "bounded",
        &mut log,
    ));
    assert_eq!(bounded["evidenceEndMs"], 242000);
    assert!(!bounded.to_string().contains("hidden"));
    for (name, args) in [
        (window, json!({"centerMs":242001})),
        (stills, json!({"timestampsMs":[242001]})),
        (chapter, json!({"startMs":243000,"endMs":250000})),
    ] {
        assert!(is_tool_error(&chat.call(name, args, "outside", &mut log)));
    }
    log.final_status(chat.turn, "completed", None);
    assert_jsonl_contract(&log, "completed");
}

#[test]
fn queued_chat_captures_cannot_inherit_the_next_question() {
    let f = fixture("queued-stale");
    let mut log = JsonlLog::new(
        &f.root,
        "queued_stale",
        f.context.task_id,
        f.context.attempt_id,
    );
    publish_chat_turn(&f, 1, |_| {});
    let claims = f.capture_dir.join("decode-once");
    fs::create_dir(&claims).unwrap();
    fs::write(claims.join("pause"), []).unwrap();
    let mut chat = McpDriver::spawn(&f, &mut log);
    chat.modern = false;
    let listed = chat.initialize(&mut log);
    let name = "dawnsight_capture_frames";
    assert!(listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .any(|v| v["name"] == name));
    for id in 101..105 {
        let call = json!({"jsonrpc":"2.0","id":id,"method":"tools/call",
            "params":{"name":name,"arguments":{"timestampsMs":[id]}}});
        writeln!(chat.stdin, "{call}").unwrap();
    }
    let context = chat.call(
        "dawnsight_get_playback_context",
        json!({}),
        "barrier",
        &mut log,
    );
    assert_eq!(text_payload(&context)["anchor"]["positionMs"], 2000);
    publish_chat_turn(&f, 2, |a| a.position_ms = 11000);
    fs::remove_file(claims.join("pause")).unwrap();
    for _ in 0..4 {
        let mut line = String::new();
        chat.stdout.read_line(&mut line).unwrap();
        let response: Value = serde_json::from_str(&line).unwrap();
        assert!(is_tool_error(&response["result"]), "{response}");
    }
    log.final_status(chat.turn, "completed", None);
    assert_jsonl_contract(&log, "completed");
}
