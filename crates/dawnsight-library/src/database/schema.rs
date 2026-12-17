/// The latest migration included in this crate.
pub const CURRENT_SCHEMA_VERSION: u32 = 12;

pub(super) const MIGRATION_1_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS series (
    id INTEGER PRIMARY KEY,
    stable_id TEXT NOT NULL UNIQUE,
    title TEXT NOT NULL,
    source TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS episodes (
    id INTEGER PRIMARY KEY,
    series_id INTEGER NOT NULL,
    stable_id TEXT NOT NULL,
    season_number INTEGER,
    episode_number INTEGER,
    title TEXT,
    duration_ms INTEGER,
    source TEXT NOT NULL,
    watch_position_ms INTEGER NOT NULL DEFAULT 0 CHECK (watch_position_ms >= 0),
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    FOREIGN KEY (series_id) REFERENCES series(id) ON DELETE CASCADE,
    UNIQUE (series_id, stable_id)
);

CREATE TABLE IF NOT EXISTS episode_chapters (
    id INTEGER PRIMARY KEY,
    episode_id INTEGER NOT NULL,
    stable_id TEXT NOT NULL,
    source TEXT NOT NULL,
    start_ms INTEGER NOT NULL CHECK (start_ms >= 0),
    end_ms INTEGER NOT NULL CHECK (end_ms > start_ms),
    spoiler_level TEXT NOT NULL,
    title TEXT,
    mainline TEXT,
    status TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    FOREIGN KEY (episode_id) REFERENCES episodes(id) ON DELETE CASCADE,
    UNIQUE (episode_id, stable_id)
);

CREATE TABLE IF NOT EXISTS chapter_assets (
    id INTEGER PRIMARY KEY,
    chapter_id INTEGER NOT NULL,
    asset_type TEXT NOT NULL,
    path TEXT NOT NULL,
    content_hash TEXT NOT NULL,
    captured_at_ms INTEGER NOT NULL,
    width INTEGER,
    height INTEGER,
    source TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    FOREIGN KEY (chapter_id) REFERENCES episode_chapters(id) ON DELETE CASCADE,
    UNIQUE (chapter_id, content_hash)
);

CREATE TABLE IF NOT EXISTS chapter_revisions (
    id INTEGER PRIMARY KEY,
    chapter_id INTEGER NOT NULL,
    revision_number INTEGER NOT NULL CHECK (revision_number > 0),
    revision_type TEXT NOT NULL,
    content TEXT NOT NULL,
    source TEXT NOT NULL,
    prompt_version TEXT NOT NULL,
    validation_report TEXT,
    status TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    FOREIGN KEY (chapter_id) REFERENCES episode_chapters(id) ON DELETE CASCADE,
    UNIQUE (chapter_id, revision_number)
);

CREATE TABLE IF NOT EXISTS agent_tasks (
    id INTEGER PRIMARY KEY,
    task_key TEXT NOT NULL UNIQUE,
    task_type TEXT NOT NULL,
    episode_id INTEGER,
    chapter_id INTEGER,
    status TEXT NOT NULL,
    session_id TEXT,
    prompt_version TEXT NOT NULL,
    output_contract_version TEXT,
    attempt_count INTEGER NOT NULL DEFAULT 0 CHECK (attempt_count >= 0),
    retry_count INTEGER NOT NULL DEFAULT 0 CHECK (retry_count >= 0),
    max_attempts INTEGER NOT NULL DEFAULT 3 CHECK (max_attempts > 0),
    validation_report TEXT,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    FOREIGN KEY (episode_id) REFERENCES episodes(id) ON DELETE CASCADE,
    FOREIGN KEY (chapter_id) REFERENCES episode_chapters(id) ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS agent_attempts (
    id INTEGER PRIMARY KEY,
    task_id INTEGER NOT NULL,
    attempt_number INTEGER NOT NULL CHECK (attempt_number > 0),
    attempt_kind TEXT NOT NULL,
    status TEXT NOT NULL,
    prompt_version TEXT NOT NULL,
    validation_report TEXT,
    started_at_ms INTEGER NOT NULL,
    finished_at_ms INTEGER,
    created_at_ms INTEGER NOT NULL,
    FOREIGN KEY (task_id) REFERENCES agent_tasks(id) ON DELETE CASCADE,
    UNIQUE (task_id, attempt_number)
);

CREATE TABLE IF NOT EXISTS question_candidates (
    id INTEGER PRIMARY KEY,
    episode_id INTEGER,
    chapter_id INTEGER,
    task_id INTEGER,
    question TEXT NOT NULL,
    source TEXT NOT NULL,
    spoiler_level TEXT NOT NULL,
    batch_key TEXT,
    dedupe_fingerprint TEXT NOT NULL UNIQUE,
    is_user_defined INTEGER NOT NULL DEFAULT 0 CHECK (is_user_defined IN (0, 1)),
    selected_at_ms INTEGER,
    created_at_ms INTEGER NOT NULL,
    FOREIGN KEY (episode_id) REFERENCES episodes(id) ON DELETE CASCADE,
    FOREIGN KEY (chapter_id) REFERENCES episode_chapters(id) ON DELETE CASCADE,
    FOREIGN KEY (task_id) REFERENCES agent_tasks(id) ON DELETE SET NULL
);

CREATE TABLE IF NOT EXISTS watch_feed_items (
    id INTEGER PRIMARY KEY,
    episode_id INTEGER,
    chapter_id INTEGER,
    revision_id INTEGER,
    task_id INTEGER,
    item_type TEXT NOT NULL,
    source TEXT NOT NULL,
    content TEXT NOT NULL,
    spoiler_level TEXT NOT NULL,
    content_version TEXT NOT NULL,
    dedupe_key TEXT NOT NULL UNIQUE,
    published_at_ms INTEGER,
    created_at_ms INTEGER NOT NULL,
    FOREIGN KEY (episode_id) REFERENCES episodes(id) ON DELETE CASCADE,
    FOREIGN KEY (chapter_id) REFERENCES episode_chapters(id) ON DELETE CASCADE,
    FOREIGN KEY (revision_id) REFERENCES chapter_revisions(id) ON DELETE SET NULL,
    FOREIGN KEY (task_id) REFERENCES agent_tasks(id) ON DELETE SET NULL
);

CREATE TABLE IF NOT EXISTS app_settings (
    key TEXT PRIMARY KEY,
    value_json TEXT NOT NULL,
    updated_at_ms INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_episodes_series ON episodes(series_id);
CREATE INDEX IF NOT EXISTS idx_chapters_episode_time ON episode_chapters(episode_id, start_ms, end_ms);
CREATE INDEX IF NOT EXISTS idx_assets_chapter ON chapter_assets(chapter_id);
CREATE INDEX IF NOT EXISTS idx_revisions_chapter ON chapter_revisions(chapter_id, revision_number);
CREATE INDEX IF NOT EXISTS idx_agent_tasks_status ON agent_tasks(status, updated_at_ms);
CREATE INDEX IF NOT EXISTS idx_agent_attempts_task ON agent_attempts(task_id, attempt_number);
CREATE INDEX IF NOT EXISTS idx_questions_chapter ON question_candidates(chapter_id, created_at_ms);
CREATE INDEX IF NOT EXISTS idx_feed_episode_published ON watch_feed_items(episode_id, published_at_ms);
"#;

pub(super) const MIGRATION_3_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS agent_task_chapters (
    task_id INTEGER NOT NULL,
    chapter_id INTEGER NOT NULL,
    created_at_ms INTEGER NOT NULL,
    PRIMARY KEY (task_id, chapter_id),
    FOREIGN KEY (task_id) REFERENCES agent_tasks(id) ON DELETE CASCADE,
    FOREIGN KEY (chapter_id) REFERENCES episode_chapters(id) ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS idx_agent_task_chapters_chapter
    ON agent_task_chapters(chapter_id, task_id);
"#;

pub(super) const MIGRATION_4_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS chat_snapshots (
    profile_id TEXT NOT NULL,
    session_id TEXT NOT NULL DEFAULT '',
    cwd TEXT,
    draft TEXT NOT NULL DEFAULT '',
    turns_json TEXT NOT NULL DEFAULT '[]',
    updated_at_ms INTEGER NOT NULL,
    PRIMARY KEY (profile_id, session_id)
);

CREATE INDEX IF NOT EXISTS idx_chat_snapshots_profile_updated
    ON chat_snapshots(profile_id, updated_at_ms DESC);

CREATE TABLE IF NOT EXISTS acp_session_hints (
    profile_id TEXT PRIMARY KEY,
    session_id TEXT NOT NULL,
    cwd TEXT NOT NULL DEFAULT '',
    updated_at_ms INTEGER NOT NULL
);
"#;

pub(super) const MIGRATION_5_SQL: &str = r#"
ALTER TABLE acp_session_hints ADD COLUMN prompt_revision TEXT;
"#;

pub(super) const MIGRATION_6_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS subtitle_index_sources (
    id INTEGER PRIMARY KEY,
    series_stable_id TEXT NOT NULL,
    season_number INTEGER NOT NULL CHECK (season_number >= 0),
    episode_number INTEGER NOT NULL CHECK (episode_number >= 0),
    subtitle_choice_id TEXT NOT NULL,
    content_hash TEXT NOT NULL,
    cue_count INTEGER NOT NULL DEFAULT 0 CHECK (cue_count >= 0),
    indexed_at_ms INTEGER NOT NULL,
    UNIQUE (series_stable_id, season_number, episode_number)
);

CREATE TABLE IF NOT EXISTS subtitle_cues (
    id INTEGER PRIMARY KEY,
    source_id INTEGER NOT NULL,
    series_stable_id TEXT NOT NULL,
    season_number INTEGER NOT NULL CHECK (season_number >= 0),
    episode_number INTEGER NOT NULL CHECK (episode_number >= 0),
    cue_index INTEGER NOT NULL CHECK (cue_index >= 0),
    start_ms INTEGER NOT NULL CHECK (start_ms >= 0),
    end_ms INTEGER NOT NULL CHECK (end_ms >= start_ms),
    text TEXT NOT NULL,
    FOREIGN KEY (source_id) REFERENCES subtitle_index_sources(id) ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS idx_subtitle_cues_series_pos
    ON subtitle_cues(series_stable_id, season_number, episode_number, start_ms, id);
CREATE INDEX IF NOT EXISTS idx_subtitle_cues_source
    ON subtitle_cues(source_id);

CREATE VIRTUAL TABLE IF NOT EXISTS subtitle_cues_fts USING fts5(
    text,
    content='subtitle_cues',
    content_rowid='id',
    tokenize='trigram'
);

CREATE TRIGGER IF NOT EXISTS subtitle_cues_ai AFTER INSERT ON subtitle_cues BEGIN
    INSERT INTO subtitle_cues_fts(rowid, text) VALUES (new.id, new.text);
END;

CREATE TRIGGER IF NOT EXISTS subtitle_cues_ad AFTER DELETE ON subtitle_cues BEGIN
    INSERT INTO subtitle_cues_fts(subtitle_cues_fts, rowid, text)
    VALUES ('delete', old.id, old.text);
END;

CREATE TRIGGER IF NOT EXISTS subtitle_cues_au AFTER UPDATE ON subtitle_cues BEGIN
    INSERT INTO subtitle_cues_fts(subtitle_cues_fts, rowid, text)
    VALUES ('delete', old.id, old.text);
    INSERT INTO subtitle_cues_fts(rowid, text) VALUES (new.id, new.text);
END;
"#;

pub(super) const MIGRATION_7_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS story_entities (
    id INTEGER PRIMARY KEY,
    series_stable_id TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('character', 'org', 'place', 'item', 'concept')),
    canonical_key TEXT NOT NULL,
    display_name TEXT NOT NULL,
    summary TEXT,
    first_seen_season INTEGER CHECK (first_seen_season IS NULL OR first_seen_season >= 0),
    first_seen_episode INTEGER CHECK (first_seen_episode IS NULL OR first_seen_episode >= 0),
    first_seen_ms INTEGER CHECK (first_seen_ms IS NULL OR first_seen_ms >= 0),
    source TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    UNIQUE (series_stable_id, canonical_key)
);

CREATE TABLE IF NOT EXISTS story_entity_aliases (
    id INTEGER PRIMARY KEY,
    series_stable_id TEXT NOT NULL,
    entity_id INTEGER NOT NULL,
    alias TEXT NOT NULL,
    alias_key TEXT NOT NULL,
    source TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    FOREIGN KEY (entity_id) REFERENCES story_entities(id) ON DELETE CASCADE,
    UNIQUE (series_stable_id, alias_key)
);

CREATE TABLE IF NOT EXISTS story_claims (
    id INTEGER PRIMARY KEY,
    series_stable_id TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('event', 'relation', 'fact', 'foreshadow', 'reveal')),
    epistemic TEXT NOT NULL CHECK (epistemic IN ('observed', 'inferred')),
    status TEXT NOT NULL CHECK (status IN ('active', 'resolved', 'superseded')),
    subject_entity_id INTEGER,
    object_entity_id INTEGER,
    predicate TEXT,
    title TEXT NOT NULL,
    summary TEXT NOT NULL,
    dedupe_key TEXT NOT NULL,
    revealed_season INTEGER NOT NULL CHECK (revealed_season >= 0),
    revealed_episode INTEGER NOT NULL CHECK (revealed_episode >= 0),
    revealed_ms INTEGER NOT NULL DEFAULT 0 CHECK (revealed_ms >= 0),
    occurred_season INTEGER CHECK (occurred_season IS NULL OR occurred_season >= 0),
    occurred_episode INTEGER CHECK (occurred_episode IS NULL OR occurred_episode >= 0),
    occurred_ms INTEGER CHECK (occurred_ms IS NULL OR occurred_ms >= 0),
    confidence REAL NOT NULL DEFAULT 0.8 CHECK (confidence >= 0.0 AND confidence <= 1.0),
    source_agent TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    FOREIGN KEY (subject_entity_id) REFERENCES story_entities(id) ON DELETE SET NULL,
    FOREIGN KEY (object_entity_id) REFERENCES story_entities(id) ON DELETE SET NULL,
    UNIQUE (series_stable_id, dedupe_key)
);

CREATE TABLE IF NOT EXISTS story_evidence (
    id INTEGER PRIMARY KEY,
    claim_id INTEGER NOT NULL,
    season_number INTEGER NOT NULL CHECK (season_number >= 0),
    episode_number INTEGER NOT NULL CHECK (episode_number >= 0),
    start_ms INTEGER NOT NULL CHECK (start_ms >= 0),
    end_ms INTEGER CHECK (end_ms IS NULL OR end_ms >= start_ms),
    quote TEXT,
    media_type TEXT NOT NULL DEFAULT 'subtitle' CHECK (media_type IN ('subtitle', 'frame', 'audio', 'video', 'metadata')),
    created_at_ms INTEGER NOT NULL,
    FOREIGN KEY (claim_id) REFERENCES story_claims(id) ON DELETE CASCADE
);

CREATE INDEX IF NOT EXISTS idx_story_entities_series
    ON story_entities(series_stable_id, kind, canonical_key);
CREATE INDEX IF NOT EXISTS idx_story_aliases_entity
    ON story_entity_aliases(entity_id);
CREATE INDEX IF NOT EXISTS idx_story_claims_series_reveal
    ON story_claims(series_stable_id, revealed_season, revealed_episode, revealed_ms);
CREATE INDEX IF NOT EXISTS idx_story_claims_subject
    ON story_claims(series_stable_id, subject_entity_id);
CREATE INDEX IF NOT EXISTS idx_story_claims_object
    ON story_claims(series_stable_id, object_entity_id);
CREATE INDEX IF NOT EXISTS idx_story_evidence_claim
    ON story_evidence(claim_id, season_number, episode_number, start_ms);
"#;

/// Migration v8:
/// 1. Allow shared aliases across distinct entities (`UNIQUE (entity_id, alias_key)`)
///    and attach optional spoiler-checked reveal coordinates to aliases.
/// 2. Expand `story_claims.status` to include `confirmed` and `disputed`.
pub(super) const MIGRATION_8_SQL: &str = r#"
CREATE TABLE story_entity_aliases_v8 (
    id INTEGER PRIMARY KEY,
    series_stable_id TEXT NOT NULL,
    entity_id INTEGER NOT NULL,
    alias TEXT NOT NULL,
    alias_key TEXT NOT NULL,
    revealed_season INTEGER CHECK (revealed_season IS NULL OR revealed_season >= 0),
    revealed_episode INTEGER CHECK (revealed_episode IS NULL OR revealed_episode >= 0),
    revealed_ms INTEGER CHECK (revealed_ms IS NULL OR revealed_ms >= 0),
    source TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    FOREIGN KEY (entity_id) REFERENCES story_entities(id) ON DELETE CASCADE,
    UNIQUE (entity_id, alias_key)
);

INSERT INTO story_entity_aliases_v8(
    id, series_stable_id, entity_id, alias, alias_key,
    revealed_season, revealed_episode, revealed_ms, source, created_at_ms
)
SELECT id, series_stable_id, entity_id, alias, alias_key,
       NULL, NULL, NULL, source, created_at_ms
FROM story_entity_aliases;

DROP TABLE story_entity_aliases;
ALTER TABLE story_entity_aliases_v8 RENAME TO story_entity_aliases;

CREATE INDEX IF NOT EXISTS idx_story_aliases_entity
    ON story_entity_aliases(entity_id);
CREATE INDEX IF NOT EXISTS idx_story_aliases_series_key
    ON story_entity_aliases(series_stable_id, alias_key);

CREATE TABLE story_claims_v8 (
    id INTEGER PRIMARY KEY,
    series_stable_id TEXT NOT NULL,
    kind TEXT NOT NULL CHECK (kind IN ('event', 'relation', 'fact', 'foreshadow', 'reveal')),
    epistemic TEXT NOT NULL CHECK (epistemic IN ('observed', 'inferred')),
    status TEXT NOT NULL CHECK (status IN ('active', 'confirmed', 'disputed', 'resolved', 'superseded')),
    subject_entity_id INTEGER,
    object_entity_id INTEGER,
    predicate TEXT,
    title TEXT NOT NULL,
    summary TEXT NOT NULL,
    dedupe_key TEXT NOT NULL,
    revealed_season INTEGER NOT NULL CHECK (revealed_season >= 0),
    revealed_episode INTEGER NOT NULL CHECK (revealed_episode >= 0),
    revealed_ms INTEGER NOT NULL DEFAULT 0 CHECK (revealed_ms >= 0),
    occurred_season INTEGER CHECK (occurred_season IS NULL OR occurred_season >= 0),
    occurred_episode INTEGER CHECK (occurred_episode IS NULL OR occurred_episode >= 0),
    occurred_ms INTEGER CHECK (occurred_ms IS NULL OR occurred_ms >= 0),
    confidence REAL NOT NULL DEFAULT 0.8 CHECK (confidence >= 0.0 AND confidence <= 1.0),
    source_agent TEXT NOT NULL,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    FOREIGN KEY (subject_entity_id) REFERENCES story_entities(id) ON DELETE SET NULL,
    FOREIGN KEY (object_entity_id) REFERENCES story_entities(id) ON DELETE SET NULL,
    UNIQUE (series_stable_id, dedupe_key)
);

INSERT INTO story_claims_v8(
    id, series_stable_id, kind, epistemic, status,
    subject_entity_id, object_entity_id, predicate,
    title, summary, dedupe_key,
    revealed_season, revealed_episode, revealed_ms,
    occurred_season, occurred_episode, occurred_ms,
    confidence, source_agent, created_at_ms, updated_at_ms
)
SELECT id, series_stable_id, kind, epistemic, status,
       subject_entity_id, object_entity_id, predicate,
       title, summary, dedupe_key,
       revealed_season, revealed_episode, revealed_ms,
       occurred_season, occurred_episode, occurred_ms,
       confidence, source_agent, created_at_ms, updated_at_ms
FROM story_claims;

CREATE TABLE story_evidence_v8 (
    id INTEGER PRIMARY KEY,
    claim_id INTEGER NOT NULL,
    season_number INTEGER NOT NULL CHECK (season_number >= 0),
    episode_number INTEGER NOT NULL CHECK (episode_number >= 0),
    start_ms INTEGER NOT NULL CHECK (start_ms >= 0),
    end_ms INTEGER CHECK (end_ms IS NULL OR end_ms >= start_ms),
    quote TEXT,
    media_type TEXT NOT NULL DEFAULT 'subtitle' CHECK (media_type IN ('subtitle', 'frame', 'audio', 'video', 'metadata')),
    created_at_ms INTEGER NOT NULL,
    FOREIGN KEY (claim_id) REFERENCES story_claims(id) ON DELETE CASCADE
);

INSERT INTO story_evidence_v8(
    id, claim_id, season_number, episode_number, start_ms, end_ms,
    quote, media_type, created_at_ms
)
SELECT id, claim_id, season_number, episode_number, start_ms, end_ms,
       quote, media_type, created_at_ms
FROM story_evidence;

DROP TABLE story_evidence;
DROP TABLE story_claims;
ALTER TABLE story_claims_v8 RENAME TO story_claims;
ALTER TABLE story_evidence_v8 RENAME TO story_evidence;

CREATE INDEX IF NOT EXISTS idx_story_claims_series_reveal
    ON story_claims(series_stable_id, revealed_season, revealed_episode, revealed_ms);
CREATE INDEX IF NOT EXISTS idx_story_claims_subject
    ON story_claims(series_stable_id, subject_entity_id);
CREATE INDEX IF NOT EXISTS idx_story_claims_object
    ON story_claims(series_stable_id, object_entity_id);
CREATE INDEX IF NOT EXISTS idx_story_evidence_claim
    ON story_evidence(claim_id, season_number, episode_number, start_ms);
"#;

// A legacy resume point is not proof that anything before it was watched.
pub(super) const MIGRATION_9_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS watched_ranges (
    media_key TEXT NOT NULL,
    replay INTEGER NOT NULL CHECK (replay IN (0,1)),
    start_ms INTEGER NOT NULL CHECK (start_ms >= 0),
    end_ms INTEGER NOT NULL CHECK (end_ms > start_ms),
    PRIMARY KEY (media_key, replay, start_ms)
) WITHOUT ROWID;
INSERT OR IGNORE INTO schema_migrations(version, applied_at_ms)
VALUES (9, CAST(strftime('%s','now') AS INTEGER) * 1000);
"#;

// No automatic attribution from reveal, first appearance or speaker metadata.
// The cue end is an upper bound on when the character learned the fact.
pub(super) const MIGRATION_10_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS story_character_knowledge (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    claim_id INTEGER NOT NULL REFERENCES story_claims(id) ON DELETE CASCADE,
    entity_id INTEGER NOT NULL REFERENCES story_entities(id) ON DELETE CASCADE,
    fact TEXT NOT NULL,
    season INTEGER NOT NULL CHECK(season >= 0),
    episode INTEGER NOT NULL CHECK(episode >= 0),
    start_ms INTEGER NOT NULL CHECK(start_ms >= 0),
    end_ms INTEGER NOT NULL CHECK(end_ms > start_ms),
    media_key TEXT NOT NULL,
    choice_id TEXT NOT NULL,
    quote TEXT NOT NULL,
    UNIQUE(claim_id, entity_id, fact, media_key, choice_id, start_ms, end_ms, quote)
);
CREATE INDEX IF NOT EXISTS idx_knowledge_actor ON story_character_knowledge(entity_id);
INSERT OR IGNORE INTO schema_migrations(version, applied_at_ms)
VALUES (10, CAST(strftime('%s','now') AS INTEGER) * 1000);
"#;

/// A full transcript version survives changes to the active search projection.
pub(super) const MIGRATION_11_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS subtitle_assets (
    series_stable_id TEXT NOT NULL,
    season_number INTEGER NOT NULL,
    episode_number INTEGER NOT NULL,
    version_key TEXT NOT NULL,
    choice_id TEXT NOT NULL,
    content_hash TEXT NOT NULL,
    cues_json TEXT NOT NULL,
    model TEXT NOT NULL,
    analyzed_ms INTEGER,
    PRIMARY KEY(series_stable_id,season_number,episode_number,version_key)
);
INSERT OR IGNORE INTO schema_migrations(version, applied_at_ms)
VALUES (11, CAST(strftime('%s','now') AS INTEGER) * 1000);
"#;

/// Zero is reserved for a completed relation-aware full track. Positive
/// ordinals refer to the host-sorted transcript, not model-supplied lines.
pub(super) const MIGRATION_12_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS story_analysis_lines (
    series_stable_id TEXT NOT NULL,
    season_number INTEGER NOT NULL,
    episode_number INTEGER NOT NULL,
    version_key TEXT NOT NULL,
    content_hash TEXT NOT NULL,
    ordinal INTEGER NOT NULL CHECK(ordinal>=0),
    PRIMARY KEY(series_stable_id,season_number,episode_number,version_key,content_hash,ordinal)
) WITHOUT ROWID;
INSERT OR IGNORE INTO schema_migrations(version, applied_at_ms)
VALUES (12, CAST(strftime('%s','now') AS INTEGER) * 1000);
"#;
