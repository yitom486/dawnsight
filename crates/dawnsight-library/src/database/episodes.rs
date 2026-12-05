use rusqlite::{params, OptionalExtension};

use super::models::{map_episode_row, map_series_row};
use super::{
    map_read_error, map_write_error, now_ms, require_text, DatabaseError, DatabaseErrorCode,
    DatabaseResult, EpisodeRecord, NewEpisode, NewSeries, Repository, SeriesRecord,
};

impl Repository<'_> {
    pub fn insert_series(&self, input: &NewSeries) -> DatabaseResult<i64> {
        require_text(&input.stable_id, "剧集标识不能为空")?;
        require_text(&input.title, "剧集标题不能为空")?;
        require_text(&input.source, "剧集来源不能为空")?;
        self.connection
            .execute(
                "INSERT INTO series(stable_id, title, source, created_at_ms, updated_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?4)",
                params![input.stable_id, input.title, input.source, now_ms()],
            )
            .map(|_| self.connection.last_insert_rowid())
            .map_err(|error| map_write_error("insert series", error))
    }

    pub fn get_series(&self, id: i64) -> DatabaseResult<Option<SeriesRecord>> {
        self.connection
            .query_row(
                "SELECT id, stable_id, title, source, created_at_ms, updated_at_ms
                 FROM series WHERE id = ?1",
                params![id],
                map_series_row,
            )
            .optional()
            .map_err(|error| map_read_error("read series", error))
    }

    pub fn get_series_by_stable_id(&self, stable_id: &str) -> DatabaseResult<Option<SeriesRecord>> {
        require_text(stable_id, "剧集标识不能为空")?;
        self.connection
            .query_row(
                "SELECT id, stable_id, title, source, created_at_ms, updated_at_ms
                 FROM series WHERE stable_id = ?1",
                params![stable_id],
                map_series_row,
            )
            .optional()
            .map_err(|error| map_read_error("read series by stable id", error))
    }

    pub fn insert_episode(&self, input: &NewEpisode) -> DatabaseResult<i64> {
        require_text(&input.stable_id, "剧集集数标识不能为空")?;
        require_text(&input.source, "剧集来源不能为空")?;
        self.connection
            .execute(
                "INSERT INTO episodes(
                    series_id, stable_id, season_number, episode_number, title,
                    duration_ms, source, watch_position_ms, created_at_ms, updated_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0, ?8, ?8)",
                params![
                    input.series_id,
                    input.stable_id,
                    input.season_number,
                    input.episode_number,
                    input.title,
                    input.duration_ms,
                    input.source,
                    now_ms(),
                ],
            )
            .map(|_| self.connection.last_insert_rowid())
            .map_err(|error| map_write_error("insert episode", error))
    }

    pub fn get_episode(&self, id: i64) -> DatabaseResult<Option<EpisodeRecord>> {
        self.connection
            .query_row(
                "SELECT id, series_id, stable_id, season_number, episode_number, title,
                        duration_ms, source, watch_position_ms, created_at_ms, updated_at_ms
                 FROM episodes WHERE id = ?1",
                params![id],
                map_episode_row,
            )
            .optional()
            .map_err(|error| map_read_error("read episode", error))
    }

    pub fn get_episode_by_stable_id(
        &self,
        series_id: i64,
        stable_id: &str,
    ) -> DatabaseResult<Option<EpisodeRecord>> {
        require_text(stable_id, "剧集集数标识不能为空")?;
        self.connection
            .query_row(
                "SELECT id, series_id, stable_id, season_number, episode_number, title,
                        duration_ms, source, watch_position_ms, created_at_ms, updated_at_ms
                 FROM episodes WHERE series_id = ?1 AND stable_id = ?2",
                params![series_id, stable_id],
                map_episode_row,
            )
            .optional()
            .map_err(|error| map_read_error("read episode by stable id", error))
    }

    /// Look up an episode using the stable series and episode identities.
    ///
    /// The media path is intentionally absent from this API.  A path may be
    /// used to locate an index entry, but it is not a durable identity.
    pub fn get_episode_by_identity(
        &self,
        series_stable_id: &str,
        episode_stable_id: &str,
    ) -> DatabaseResult<Option<EpisodeRecord>> {
        require_text(series_stable_id, "剧集标识不能为空")?;
        require_text(episode_stable_id, "剧集集数标识不能为空")?;
        self.connection
            .query_row(
                "SELECT e.id, e.series_id, e.stable_id, e.season_number, e.episode_number,
                        e.title, e.duration_ms, e.source, e.watch_position_ms,
                        e.created_at_ms, e.updated_at_ms
                 FROM episodes e
                 INNER JOIN series s ON s.id = e.series_id
                 WHERE s.stable_id = ?1 AND e.stable_id = ?2",
                params![series_stable_id, episode_stable_id],
                map_episode_row,
            )
            .optional()
            .map_err(|error| map_read_error("read episode by identity", error))
    }

    /// Insert an episode only when its explicit series/episode identity is
    /// absent, then return the durable record.
    ///
    /// Existing metadata is never overwritten.  This makes repeated worker
    /// execution and path changes safe while keeping the caller responsible
    /// for supplying a real `series_id` and stable episode key.
    pub fn get_or_create_episode(&self, input: &NewEpisode) -> DatabaseResult<EpisodeRecord> {
        validate_new_episode(input)?;
        self.connection
            .execute(
                "INSERT INTO episodes(
                    series_id, stable_id, season_number, episode_number, title,
                    duration_ms, source, watch_position_ms, created_at_ms, updated_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0, ?8, ?8)
                 ON CONFLICT(series_id, stable_id) DO NOTHING",
                params![
                    input.series_id,
                    input.stable_id,
                    input.season_number,
                    input.episode_number,
                    input.title,
                    input.duration_ms,
                    input.source,
                    now_ms(),
                ],
            )
            .map_err(|error| map_write_error("get or create episode", error))?;

        self.get_episode_by_stable_id(input.series_id, &input.stable_id)?
            .ok_or_else(|| {
                DatabaseError::new(
                    DatabaseErrorCode::QueryFailed,
                    "应用数据存储读取失败，请重试",
                    Some("episode disappeared after idempotent insert".to_string()),
                )
            })
    }

    pub fn set_app_setting(&self, key: &str, value_json: &str) -> DatabaseResult<()> {
        require_text(key, "设置键不能为空")?;
        require_text(value_json, "设置值不能为空")?;
        self.connection
            .execute(
                "INSERT INTO app_settings(key, value_json, updated_at_ms)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(key) DO UPDATE SET value_json = excluded.value_json,
                 updated_at_ms = excluded.updated_at_ms",
                params![key, value_json, now_ms()],
            )
            .map(|_| ())
            .map_err(|error| map_write_error("write app setting", error))
    }

    pub fn get_app_setting(&self, key: &str) -> DatabaseResult<Option<String>> {
        self.connection
            .query_row(
                "SELECT value_json FROM app_settings WHERE key = ?1",
                params![key],
                |row| row.get(0),
            )
            .optional()
            .map_err(|error| map_read_error("read app setting", error))
    }
}

fn validate_new_episode(input: &NewEpisode) -> DatabaseResult<()> {
    if input.series_id <= 0 {
        return Err(DatabaseError::invalid_input("剧集所属标识无效"));
    }
    require_text(&input.stable_id, "剧集集数标识不能为空")?;
    require_text(&input.source, "剧集来源不能为空")?;
    if input.season_number.is_some_and(|season| season <= 0)
        || input.episode_number.is_some_and(|episode| episode <= 0)
    {
        return Err(DatabaseError::invalid_input("剧集季集编号必须大于零"));
    }
    Ok(())
}
