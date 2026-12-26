//! SQLite 本地曲库，在已发布的第 3 版曲库中追加独立的本机歌单表。
//!
//! 关键设计：
//! - 路径可注入（`open_at`），测试严禁触碰真实用户配置目录；
//! - 兼容已有的Python版 `library.db`，并在检测到初版Rust迁移建的旧列结构时自动平滑迁移；
//! - 库内时间戳沿用Python版的Unix秒（REAL），对外传输模型统一转为Unix毫秒，兼容双向读取。

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use anyhow::{anyhow, Result};
use rusqlite::{params, Connection};

use crate::models::{
    is_plain_file_name, CachedTrackItem, DownloadTask, PlayHistoryItem, TaskAction, Video,
};

mod playlists;
pub use playlists::PlaylistError;

/// 既有曲库的user_version，变更表结构时需同时评估数据迁移。
const SCHEMA_VERSION: i32 = 3;
/// 播放历史保留上限。
const PLAY_HISTORY_LIMIT: i64 = 200;
/// 搜索历史保留上限。
const SEARCH_HISTORY_LIMIT: i64 = 50;

/// 通过互斥锁共享sqlite连接的本地曲库存储。
#[derive(Clone)]
pub struct LibraryDb {
    conn: Arc<Mutex<Connection>>,
    db_path: PathBuf,
    /// 从共享配置读取的最近播放条数上限。
    history_limit: i64,
}

/// 将任意毫秒或秒时间戳归一化为库内使用的Unix秒（REAL）。
fn to_db_seconds(ts: i64) -> f64 {
    if ts <= 0 {
        return chrono_now_sec();
    }
    if ts > 10_000_000_000 {
        (ts as f64) / 1000.0
    } else {
        ts as f64
    }
}

/// 将库内保存的秒（或历史遗留毫秒）时间戳统一转为前端使用的Unix毫秒。
fn from_db_timestamp_ms(ts: f64) -> i64 {
    if !ts.is_finite() || ts <= 0.0 {
        return 0;
    }
    if ts > 10_000_000_000.0 {
        ts.round() as i64
    } else {
        (ts * 1000.0).round() as i64
    }
}

/// 取得当前Unix秒时间戳（浮点），系统时钟异常时返回0。
fn chrono_now_sec() -> f64 {
    use std::time::{SystemTime, UNIX_EPOCH};
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// 查询某张表当前已存在的列名集合，用于检测是否需要从初版Rust表结构迁移。
fn table_columns(conn: &Connection, table: &str) -> Result<HashSet<String>> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let cols = stmt
        .query_map([], |row| row.get::<_, String>(1))?
        .collect::<std::result::Result<HashSet<_>, _>>()?;
    Ok(cols)
}

impl LibraryDb {
    /// 打开默认配置目录下的 `BiliMusic/library.db`。
    ///
    /// # Errors
    /// 系统配置目录不可用、数据库打开失败或表结构初始化失败时返回错误。
    pub fn new() -> Result<Self> {
        let config_dir = dirs::config_dir()
            .or_else(dirs::data_local_dir)
            .ok_or_else(|| anyhow!("无法获取用户配置目录"))?
            .join("BiliMusic");
        Self::open_at(config_dir.join("library.db"))
    }

    /// 打开指定路径的sqlite数据库（测试必须通过此入口注入沙箱路径）。
    ///
    /// # Errors
    /// 目录创建失败、数据库连接失败或建表/迁移失败时返回错误。
    pub fn open_at(db_path: PathBuf) -> Result<Self> {
        if let Some(parent) = db_path.parent() {
            std::fs::create_dir_all(parent)?;
        }

        let conn = Connection::open(&db_path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        conn.pragma_update(None, "busy_timeout", 3000)?;
        conn.pragma_update(None, "synchronous", "NORMAL")?;
        // SQLite 按连接开启外键，删除歌单时只级联清理该歌单成员。
        conn.pragma_update(None, "foreign_keys", true)?;

        let db = Self {
            conn: Arc::new(Mutex::new(conn)),
            db_path,
            history_limit: PLAY_HISTORY_LIMIT,
        };
        db.init_and_migrate_tables()?;
        Ok(db)
    }

    /// 应用启动时注入用户设置，所有连接副本保持相同限制。
    pub fn with_history_limit(mut self, limit: i64) -> Self {
        self.history_limit = limit.clamp(1, 2000);
        self
    }

    /// 返回当前数据库文件路径。
    pub fn path(&self) -> &Path {
        &self.db_path
    }

    /// 幂等保留 Python 版曲库结构并扩展本机歌单，遇到初版 Rust 旧表时无损迁移。
    fn init_and_migrate_tables(&self) -> Result<()> {
        let conn = self.conn.lock().map_err(|_| anyhow!("数据库锁已损坏"))?;

        // 1. 兼容迁移：初版Rust建的 cached_tracks 没有 file_name 列
        let cached_cols = table_columns(&conn, "cached_tracks")?;
        if !cached_cols.is_empty() && !cached_cols.contains("file_name") {
            conn.execute_batch(
                "BEGIN IMMEDIATE;
                 ALTER TABLE cached_tracks RENAME TO cached_tracks_legacy_rust;
                 CREATE TABLE cached_tracks (
                     file_name   TEXT PRIMARY KEY,
                     bvid        TEXT NOT NULL DEFAULT '',
                     cid         INTEGER NOT NULL DEFAULT 0,
                     quality_id  INTEGER NOT NULL DEFAULT 0,
                     codec       TEXT NOT NULL DEFAULT '',
                     bandwidth   INTEGER NOT NULL DEFAULT 0,
                     title       TEXT NOT NULL DEFAULT '',
                     author      TEXT NOT NULL DEFAULT '',
                     page_index  INTEGER NOT NULL DEFAULT 1,
                     page_title  TEXT NOT NULL DEFAULT '',
                     multipart   INTEGER NOT NULL DEFAULT 0,
                     duration    INTEGER NOT NULL DEFAULT 0,
                     cover_url   TEXT NOT NULL DEFAULT '',
                     size_bytes  INTEGER NOT NULL DEFAULT 0,
                     cached_at   REAL NOT NULL DEFAULT 0
                 );",
            )?;
            /// 初版Rust迁移遗留的缓存索引行，仅用于一次性无损迁移到标准schema。
            struct LegacyCachedRow {
                bvid: String,
                cid: i64,
                title: String,
                part: String,
                artist: String,
                cover: String,
                duration: i64,
                quality_id: i32,
                size_bytes: i64,
                cached_at: f64,
                file_path: String,
            }

            let legacy_rows: Vec<LegacyCachedRow> = {
                let mut stmt = conn.prepare(
                    "SELECT bvid, cid, title, part, artist, cover, duration, quality_id, size_bytes, cached_at, file_path
                     FROM cached_tracks_legacy_rust",
                )?;
                let iter = stmt.query_map([], |r| {
                    Ok(LegacyCachedRow {
                        bvid: r.get(0)?,
                        cid: r.get(1)?,
                        title: r.get(2)?,
                        part: r.get(3)?,
                        artist: r.get(4)?,
                        cover: r.get(5)?,
                        duration: r.get(6)?,
                        quality_id: r.get(7)?,
                        size_bytes: r.get(8)?,
                        cached_at: r.get::<_, f64>(9)?,
                        file_path: r.get(10)?,
                    })
                })?;
                iter.filter_map(|r| r.ok()).collect()
            };
            for row in legacy_rows {
                let file_name = Path::new(&row.file_path)
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_string();
                if !is_plain_file_name(&file_name) {
                    continue;
                }
                let sec = if row.cached_at > 10_000_000_000.0 {
                    row.cached_at / 1000.0
                } else {
                    row.cached_at
                };
                conn.execute(
                    "INSERT OR REPLACE INTO cached_tracks
                     (file_name, bvid, cid, quality_id, codec, bandwidth, title, author, page_index,
                      page_title, multipart, duration, cover_url, size_bytes, cached_at)
                     VALUES (?1, ?2, ?3, ?4, '', 0, ?5, ?6, 1, ?7, 0, ?8, ?9, ?10, ?11)",
                    params![
                        file_name,
                        row.bvid,
                        row.cid,
                        row.quality_id,
                        row.title,
                        row.artist,
                        row.part,
                        row.duration,
                        row.cover,
                        row.size_bytes,
                        sec
                    ],
                )?;
            }
            conn.execute_batch("DROP TABLE cached_tracks_legacy_rust; COMMIT;")?;
        }

        // 2. 兼容迁移：初版Rust建的 play_history 列名为 artist/part/cover 而非 author/page_title/cover_url
        let history_cols = table_columns(&conn, "play_history")?;
        if !history_cols.is_empty() && !history_cols.contains("author") {
            conn.execute_batch(
                "BEGIN IMMEDIATE;
                 ALTER TABLE play_history RENAME TO play_history_legacy_rust;
                 CREATE TABLE play_history (
                     bvid        TEXT NOT NULL,
                     cid         INTEGER NOT NULL,
                     page_index  INTEGER NOT NULL DEFAULT 1,
                     title       TEXT NOT NULL DEFAULT '',
                     author      TEXT NOT NULL DEFAULT '',
                     page_title  TEXT NOT NULL DEFAULT '',
                     multipart   INTEGER NOT NULL DEFAULT 0,
                     duration    INTEGER NOT NULL DEFAULT 0,
                     cover_url   TEXT NOT NULL DEFAULT '',
                     played_at   REAL NOT NULL DEFAULT 0,
                     PRIMARY KEY (bvid, cid)
                 );
                 INSERT OR REPLACE INTO play_history
                     (bvid, cid, page_index, title, author, page_title, multipart, duration, cover_url, played_at)
                 SELECT
                     bvid, cid, 1, title, artist, part, 0, duration, cover,
                     CASE WHEN played_at > 10000000000 THEN played_at / 1000.0 ELSE played_at END
                 FROM play_history_legacy_rust;
                 DROP TABLE play_history_legacy_rust;
                 COMMIT;",
            )?;
        }

        // 3. 按Python版标准幂等建表与索引
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS cached_tracks (
                 file_name   TEXT PRIMARY KEY,
                 bvid        TEXT NOT NULL DEFAULT '',
                 cid         INTEGER NOT NULL DEFAULT 0,
                 quality_id  INTEGER NOT NULL DEFAULT 0,
                 codec       TEXT NOT NULL DEFAULT '',
                 bandwidth   INTEGER NOT NULL DEFAULT 0,
                 title       TEXT NOT NULL DEFAULT '',
                 author      TEXT NOT NULL DEFAULT '',
                 page_index  INTEGER NOT NULL DEFAULT 1,
                 page_title  TEXT NOT NULL DEFAULT '',
                 multipart   INTEGER NOT NULL DEFAULT 0,
                 duration    INTEGER NOT NULL DEFAULT 0,
                 cover_url   TEXT NOT NULL DEFAULT '',
                 size_bytes  INTEGER NOT NULL DEFAULT 0,
                 cached_at   REAL NOT NULL DEFAULT 0
             );
             CREATE INDEX IF NOT EXISTS idx_cached_tracks_video ON cached_tracks (bvid, cid);
             CREATE TABLE IF NOT EXISTS download_tasks (
                 bvid        TEXT PRIMARY KEY,
                 title       TEXT NOT NULL DEFAULT '',
                 author      TEXT NOT NULL DEFAULT '',
                 cover_url   TEXT NOT NULL DEFAULT '',
                 total_pages INTEGER NOT NULL DEFAULT 0,
                 done_pages  INTEGER NOT NULL DEFAULT 0,
                 bytes_done  INTEGER NOT NULL DEFAULT 0,
                 page_index  INTEGER NOT NULL DEFAULT 0,
                 state       TEXT NOT NULL DEFAULT 'paused',
                 error       TEXT NOT NULL DEFAULT '',
                 created_at  REAL NOT NULL DEFAULT 0,
                 updated_at  REAL NOT NULL DEFAULT 0
             );
             CREATE TABLE IF NOT EXISTS play_history (
                 bvid        TEXT NOT NULL,
                 cid         INTEGER NOT NULL,
                 page_index  INTEGER NOT NULL DEFAULT 1,
                 title       TEXT NOT NULL DEFAULT '',
                 author      TEXT NOT NULL DEFAULT '',
                 page_title  TEXT NOT NULL DEFAULT '',
                 multipart   INTEGER NOT NULL DEFAULT 0,
                 duration    INTEGER NOT NULL DEFAULT 0,
                 cover_url   TEXT NOT NULL DEFAULT '',
                 played_at   REAL NOT NULL DEFAULT 0,
                 PRIMARY KEY (bvid, cid)
             );
             CREATE TABLE IF NOT EXISTS search_history (
                 keyword     TEXT PRIMARY KEY NOT NULL,
                 searched_at REAL NOT NULL DEFAULT 0
             );",
        )?;
        // 歌单无需修改历史、缓存或下载表。标识不复用，防止已删除歌单的旧请求命中新歌单。
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS local_playlists (
                 id   INTEGER PRIMARY KEY AUTOINCREMENT,
                 name TEXT NOT NULL UNIQUE
             );
             CREATE TABLE IF NOT EXISTS local_playlist_tracks (
                 playlist_id INTEGER NOT NULL REFERENCES local_playlists(id) ON DELETE CASCADE,
                 bvid        TEXT NOT NULL,
                 cid         INTEGER NOT NULL,
                 position    INTEGER NOT NULL,
                 aid         INTEGER NOT NULL,
                 title       TEXT NOT NULL,
                 cover_url   TEXT NOT NULL,
                 author      TEXT NOT NULL,
                 owner_mid   INTEGER NOT NULL,
                 page_number INTEGER NOT NULL,
                 page_title  TEXT NOT NULL,
                 duration    INTEGER NOT NULL,
                 PRIMARY KEY (playlist_id, bvid, cid)
             );
             CREATE INDEX IF NOT EXISTS idx_local_playlist_order
                 ON local_playlist_tracks (playlist_id, position);",
        )?;
        conn.pragma_update(None, "user_version", SCHEMA_VERSION)?;
        Ok(())
    }

    /// 按入队时间读取下载快照；数据库锁或查询失败时返回错误。
    pub fn downloads(&self) -> Result<Vec<DownloadTask>> {
        let conn = self.conn.lock().map_err(|_| anyhow!("数据库锁已损坏"))?;
        let mut stmt = conn.prepare(
            "SELECT bvid,title,total_pages,done_pages,bytes_done,page_index,state,error
            FROM download_tasks ORDER BY created_at,rowid",
        )?;
        let tasks = stmt
            .query_map([], |row| {
                Ok(DownloadTask {
                    bvid: row.get(0)?,
                    title: row.get(1)?,
                    total_pages: row.get(2)?,
                    done_pages: row.get(3)?,
                    bytes_done: row.get(4)?,
                    page_index: row.get(5)?,
                    state: row.get(6)?,
                    error: row.get(7)?,
                })
            })?
            .collect::<rusqlite::Result<_>>()?;
        Ok(tasks)
    }

    /// 同一合集只保留一条任务；重复点击不能重置正在下载的进度。写库失败返回错误。
    pub fn enqueue(&self, video: &Video) -> Result<()> {
        let conn = self.conn.lock().map_err(|_| anyhow!("数据库锁已损坏"))?;
        conn.execute("INSERT INTO download_tasks(bvid,title,author,cover_url,total_pages,state,created_at,updated_at)
          VALUES(?1,?2,?3,?4,?5,'pending',?6,?6)
          ON CONFLICT(bvid) DO UPDATE SET state='pending',error='',updated_at=excluded.updated_at
          WHERE state NOT IN ('pending','running')",
          params![video.bvid,video.title,video.owner_name,video.pic,video.pages.len(),chrono_now_sec()])?;
        Ok(())
    }

    /// 启动时未完成的任务必须由用户手动恢复；写库失败则返回错误。
    pub fn reset_downloads(&self) -> Result<()> {
        let conn = self.conn.lock().map_err(|_| anyhow!("数据库锁已损坏"))?;
        conn.execute("UPDATE download_tasks SET state='paused',error='',updated_at=?1 WHERE state NOT IN ('done','paused')",[chrono_now_sec()])?;
        Ok(())
    }

    /// 执行单条或批量操作，删除任务只移除记录。参数缺失或写库失败返回错误。
    pub fn control_download(&self, action: &TaskAction, bvid: Option<&str>) -> Result<()> {
        use TaskAction::*;
        let conn = self.conn.lock().map_err(|_| anyhow!("数据库锁已损坏"))?;
        let now = chrono_now_sec();
        let target = match action {
            Pause | Resume | Remove => Some(
                bvid.filter(|s| !s.is_empty())
                    .ok_or_else(|| anyhow!("缺少任务标识"))?,
            ),
            _ => None,
        };
        match action {
            Pause | PauseAll => conn.execute("UPDATE download_tasks SET state='paused',updated_at=?1 WHERE state IN ('pending','running') AND (?2 IS NULL OR bvid=?2)",params![now,target])?,
            Resume | ResumeAll => conn.execute("UPDATE download_tasks SET state='pending',error='',updated_at=?1 WHERE state IN ('paused','failed') AND (?2 IS NULL OR bvid=?2)",params![now,target])?,
            Remove => conn.execute("DELETE FROM download_tasks WHERE bvid=?1",[target])?,
            ClearDone => conn.execute("DELETE FROM download_tasks WHERE state='done'",[])?,
        };
        Ok(())
    }

    /// 原子记录当前分P进度；遇到失败同时暂停待执行任务，避免连续触发风控。事务失败时返回错误。
    pub fn save_progress(&self, task: &DownloadTask) -> Result<()> {
        let mut conn = self.conn.lock().map_err(|_| anyhow!("数据库锁已损坏"))?;
        let tx = conn.transaction()?;
        let now = chrono_now_sec();
        tx.execute("UPDATE download_tasks SET total_pages=?1,done_pages=?2,bytes_done=?3,page_index=?4,state=?5,error=?6,updated_at=?7 WHERE bvid=?8",
            params![task.total_pages,task.done_pages,task.bytes_done,task.page_index,task.state,task.error,now,task.bvid])?;
        if task.state == "failed" {
            tx.execute(
                "UPDATE download_tasks SET state='paused',updated_at=?1 WHERE state='pending'",
                [now],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    // ------------------------------------------------------------ 播放历史

    /// 按 `(bvid, cid)` 更新最近播放记录并按配置上限保留记录。
    ///
    /// # Errors
    /// 数据库加锁失败或SQL执行失败时返回错误。
    pub fn record_play_history(&self, item: &PlayHistoryItem) -> Result<()> {
        if item.bvid.trim().is_empty() || item.cid <= 0 {
            return Ok(());
        }
        let conn = self.conn.lock().map_err(|_| anyhow!("数据库锁已损坏"))?;
        let played_sec = to_db_seconds(item.played_at);
        let page_index = item.page_index.max(1);
        let multipart = if !item.part.is_empty() && item.part != item.title {
            1
        } else {
            0
        };

        conn.execute(
            "INSERT INTO play_history
                (bvid, cid, page_index, title, author, page_title, multipart, duration, cover_url, played_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT(bvid, cid) DO UPDATE SET
                page_index = excluded.page_index,
                title      = excluded.title,
                author     = excluded.author,
                page_title = excluded.page_title,
                multipart  = excluded.multipart,
                duration   = excluded.duration,
                cover_url  = excluded.cover_url,
                played_at  = excluded.played_at",
            params![
                item.bvid,
                item.cid,
                page_index,
                item.title,
                item.artist,
                item.part,
                multipart,
                item.duration.max(0),
                item.cover,
                played_sec,
            ],
        )?;

        conn.execute(
            "DELETE FROM play_history WHERE rowid NOT IN (
                SELECT rowid FROM play_history ORDER BY played_at DESC, rowid DESC LIMIT ?1
            )",
            params![self.history_limit],
        )?;

        Ok(())
    }

    /// 按最近播放时间倒序按配置上限读取播放记录。
    ///
    /// # Errors
    /// 数据库加锁失败或查询失败时返回错误。
    pub fn get_play_history(&self) -> Result<Vec<PlayHistoryItem>> {
        let conn = self.conn.lock().map_err(|_| anyhow!("数据库锁已损坏"))?;
        let mut stmt = conn.prepare(
            "SELECT bvid, cid, page_index, title, page_title, author, cover_url, duration, played_at
             FROM play_history
             ORDER BY played_at DESC, rowid DESC
             LIMIT ?1",
        )?;

        let rows = stmt.query_map(params![self.history_limit], |row| {
            let bvid: String = row.get(0)?;
            let cid: i64 = row.get(1)?;
            let page_index: i32 = row.get::<_, i32>(2).unwrap_or(1).max(1);
            let title: String = row.get(3)?;
            let part: String = row.get(4)?;
            let artist: String = row.get(5)?;
            let cover: String = row.get(6)?;
            let duration: i64 = row.get::<_, i64>(7).unwrap_or(0).max(0);
            let played_at: f64 = row.get::<_, f64>(8).unwrap_or(0.0);
            Ok(PlayHistoryItem {
                bvid,
                cid,
                page_index,
                title,
                part,
                artist,
                cover,
                duration,
                played_at: from_db_timestamp_ms(played_at),
            })
        })?;

        let mut list = Vec::new();
        for r in rows {
            let item = r?;
            if !item.bvid.is_empty() && item.cid > 0 {
                list.push(item);
            }
        }
        Ok(list)
    }

    /// 清空播放历史，保留缓存索引与搜索历史。
    ///
    /// # Errors
    /// 数据库加锁失败或删除失败时返回错误。
    pub fn clear_play_history(&self) -> Result<()> {
        let conn = self.conn.lock().map_err(|_| anyhow!("数据库锁已损坏"))?;
        conn.execute("DELETE FROM play_history", [])?;
        Ok(())
    }

    // ------------------------------------------------------------ 搜索历史

    /// 更新关键词搜索时间并裁剪至最近50条；空白关键词直接忽略。
    ///
    /// # Errors
    /// 数据库加锁失败或SQL执行失败时返回错误。
    pub fn record_search(&self, keyword: &str) -> Result<()> {
        let trimmed = keyword.trim();
        if trimmed.is_empty() {
            return Ok(());
        }
        let conn = self.conn.lock().map_err(|_| anyhow!("数据库锁已损坏"))?;
        let now_sec = chrono_now_sec();
        conn.execute(
            "INSERT INTO search_history (keyword, searched_at) VALUES (?1, ?2)
             ON CONFLICT(keyword) DO UPDATE SET searched_at = excluded.searched_at",
            params![trimmed, now_sec],
        )?;

        conn.execute(
            "DELETE FROM search_history WHERE rowid NOT IN (
                SELECT rowid FROM search_history ORDER BY searched_at DESC, rowid DESC LIMIT ?1
            )",
            params![SEARCH_HISTORY_LIMIT],
        )?;

        Ok(())
    }

    /// 按最近搜索时间倒序读取最多50个关键词。
    ///
    /// # Errors
    /// 数据库加锁失败或查询失败时返回错误。
    pub fn get_search_history(&self) -> Result<Vec<String>> {
        let conn = self.conn.lock().map_err(|_| anyhow!("数据库锁已损坏"))?;
        let mut stmt = conn.prepare(
            "SELECT keyword FROM search_history ORDER BY searched_at DESC, rowid DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![SEARCH_HISTORY_LIMIT], |row| row.get::<_, String>(0))?;

        let mut list = Vec::new();
        for r in rows {
            let kw = r?.trim().to_string();
            if !kw.is_empty() {
                list.push(kw);
            }
        }
        Ok(list)
    }

    /// 删除单条搜索关键词记录。
    ///
    /// # Errors
    /// 数据库加锁失败或删除失败时返回错误。
    pub fn remove_search_history(&self, keyword: &str) -> Result<bool> {
        let trimmed = keyword.trim();
        if trimmed.is_empty() {
            return Ok(false);
        }
        let conn = self.conn.lock().map_err(|_| anyhow!("数据库锁已损坏"))?;
        let affected = conn.execute(
            "DELETE FROM search_history WHERE keyword = ?1",
            params![trimmed],
        )?;
        Ok(affected > 0)
    }

    /// 清空全部搜索历史。
    ///
    /// # Errors
    /// 数据库加锁失败或删除失败时返回错误。
    pub fn clear_search_history(&self) -> Result<()> {
        let conn = self.conn.lock().map_err(|_| anyhow!("数据库锁已损坏"))?;
        conn.execute("DELETE FROM search_history", [])?;
        Ok(())
    }

    // ------------------------------------------------------------ 缓存索引

    /// 按 `file_name` 写入或更新缓存索引，重复记录保留首次 `cached_at` 不刷新。
    ///
    /// # Errors
    /// 文件名非法、数据库加锁失败或SQL执行失败时返回错误。
    pub fn record_cache_index(&self, item: &CachedTrackItem) -> Result<()> {
        let file_name = if !item.file_name.is_empty() {
            item.file_name.clone()
        } else {
            Path::new(&item.file_path)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string()
        };
        if !is_plain_file_name(&file_name) {
            return Err(anyhow!("非法的缓存索引文件名"));
        }

        let conn = self.conn.lock().map_err(|_| anyhow!("数据库锁已损坏"))?;
        let cached_sec = to_db_seconds(item.cached_at);
        let page_index = item.page_index.max(1);
        let multipart = if !item.part.is_empty() && item.part != item.title {
            1
        } else {
            0
        };

        // 冲突时保留原有的 cached_at，与Python版 CacheIndex.remember 语义一致
        conn.execute(
            "INSERT INTO cached_tracks
                (file_name, bvid, cid, quality_id, codec, bandwidth, title, author, page_index,
                 page_title, multipart, duration, cover_url, size_bytes, cached_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)
             ON CONFLICT(file_name) DO UPDATE SET
                bvid       = excluded.bvid,
                cid        = excluded.cid,
                quality_id = excluded.quality_id,
                codec      = excluded.codec,
                bandwidth  = excluded.bandwidth,
                title      = excluded.title,
                author     = excluded.author,
                page_index = excluded.page_index,
                page_title = excluded.page_title,
                multipart  = excluded.multipart,
                duration   = excluded.duration,
                cover_url  = excluded.cover_url,
                size_bytes = CASE WHEN excluded.size_bytes > 0 THEN excluded.size_bytes ELSE cached_tracks.size_bytes END",
            params![
                file_name,
                item.bvid,
                item.cid,
                item.quality_id,
                item.codec,
                item.bandwidth.max(0),
                item.title,
                item.artist,
                page_index,
                item.part,
                multipart,
                item.duration.max(0),
                item.cover,
                item.size_bytes.max(0),
                cached_sec,
            ],
        )?;
        Ok(())
    }

    /// 按 `(bvid, cid)` 在索引中反查已落盘且磁盘文件仍存在的最佳缓存记录。
    ///
    /// 指定 `preferred_quality` 时优先精准匹配；未指定时按 `(bandwidth, quality_id)` 选最高档。
    ///
    /// # Errors
    /// 数据库加锁失败或查询失败时返回错误。
    pub fn find_cached_track(
        &self,
        bvid: &str,
        cid: i64,
        preferred_quality: Option<i32>,
        cache_dir: &Path,
    ) -> Result<Option<CachedTrackItem>> {
        let conn = self.conn.lock().map_err(|_| anyhow!("数据库锁已损坏"))?;
        let mut stmt = conn.prepare(
            "SELECT file_name, bvid, cid, page_index, title, page_title, author, cover_url,
                    duration, quality_id, codec, bandwidth, size_bytes, cached_at
             FROM cached_tracks
             WHERE bvid = ?1 AND cid = ?2",
        )?;

        let rows = stmt.query_map(params![bvid, cid], |row| {
            decode_cached_track_row(row, cache_dir)
        })?;

        let mut candidates = Vec::new();
        for r in rows {
            if let Some(item) = r? {
                let path = Path::new(&item.file_path);
                if path
                    .metadata()
                    .map(|m| m.is_file() && m.len() > 0)
                    .unwrap_or(false)
                {
                    candidates.push(item);
                }
            }
        }

        if let Some(qid) = preferred_quality {
            if let Some(exact) = candidates
                .iter()
                .filter(|c| c.quality_id == qid)
                .max_by(|a, b| a.bandwidth.cmp(&b.bandwidth))
                .cloned()
            {
                return Ok(Some(exact));
            }
            return Ok(None);
        }

        let best = candidates.into_iter().max_by(|a, b| {
            a.bandwidth
                .cmp(&b.bandwidth)
                .then_with(|| a.quality_id.cmp(&b.quality_id))
        });
        Ok(best)
    }

    /// 按写入倒序读取全部已缓存曲目，并结合当前缓存目录拼出完整 `file_path`。
    ///
    /// # Errors
    /// 数据库加锁失败或查询失败时返回错误。
    pub fn get_cached_tracks(&self, cache_dir: &Path) -> Result<Vec<CachedTrackItem>> {
        let conn = self.conn.lock().map_err(|_| anyhow!("数据库锁已损坏"))?;
        let mut stmt = conn.prepare(
            "SELECT file_name, bvid, cid, page_index, title, page_title, author, cover_url,
                    duration, quality_id, codec, bandwidth, size_bytes, cached_at
             FROM cached_tracks
             ORDER BY rowid DESC",
        )?;

        let rows = stmt.query_map([], |row| decode_cached_track_row(row, cache_dir))?;
        let mut list = Vec::new();
        for r in rows {
            if let Some(item) = r? {
                list.push(item);
            }
        }
        Ok(list)
    }

    /// 按索引主键查找单条缓存，批量上传时避免逐首扫描整个曲库。
    ///
    /// # Errors
    /// 数据库加锁或读取失败时返回错误，无效文件名和缺失记录返回空值。
    pub fn cached_by_name(
        &self,
        file_name: &str,
        cache_dir: &Path,
    ) -> Result<Option<CachedTrackItem>> {
        if !is_plain_file_name(file_name) {
            return Ok(None);
        }
        let conn = self.conn.lock().map_err(|_| anyhow!("数据库锁已损坏"))?;
        let mut stmt = conn.prepare(
            "SELECT file_name, bvid, cid, page_index, title, page_title, author, cover_url,
                    duration, quality_id, codec, bandwidth, size_bytes, cached_at
             FROM cached_tracks WHERE file_name = ?1",
        )?;
        let mut rows = stmt.query([file_name])?;
        match rows.next()? {
            Some(row) => Ok(decode_cached_track_row(row, cache_dir)?),
            None => Ok(None),
        }
    }

    /// 按纯文件名删除单条缓存索引记录。
    ///
    /// # Errors
    /// 数据库加锁失败或删除失败时返回错误。
    pub fn delete_cached_track(&self, file_name: &str) -> Result<bool> {
        if !is_plain_file_name(file_name) {
            return Ok(false);
        }
        let conn = self.conn.lock().map_err(|_| anyhow!("数据库锁已损坏"))?;
        let affected = conn.execute(
            "DELETE FROM cached_tracks WHERE file_name = ?1",
            params![file_name],
        )?;
        Ok(affected > 0)
    }

    /// 将索引与磁盘现存文件对账，剪掉文件已被手删的僵尸记录。
    ///
    /// # Errors
    /// 数据库加锁失败或删除失败时返回错误。
    pub fn prune_cached_tracks(&self, alive_file_names: &[String]) -> Result<usize> {
        let conn = self.conn.lock().map_err(|_| anyhow!("数据库锁已损坏"))?;
        if alive_file_names.is_empty() {
            let n = conn.execute("DELETE FROM cached_tracks", [])?;
            return Ok(n);
        }

        let alive_set: HashSet<&str> = alive_file_names.iter().map(String::as_str).collect();
        let existing: Vec<String> = {
            let mut stmt = conn.prepare("SELECT file_name FROM cached_tracks")?;
            let iter = stmt.query_map([], |r| r.get::<_, String>(0))?;
            iter.filter_map(|r| r.ok()).collect()
        };

        let mut removed = 0usize;
        for name in existing {
            if !alive_set.contains(name.as_str()) {
                removed += conn.execute(
                    "DELETE FROM cached_tracks WHERE file_name = ?1",
                    params![name],
                )?;
            }
        }
        Ok(removed)
    }
}

/// 将 `cached_tracks` 查询行解码为前端模型，遇到非法文件名或缺失 `bvid`/`cid` 时返回 `None`。
fn decode_cached_track_row(
    row: &rusqlite::Row<'_>,
    cache_dir: &Path,
) -> rusqlite::Result<Option<CachedTrackItem>> {
    let file_name: String = row.get(0)?;
    let bvid: String = row.get(1)?;
    let cid: i64 = row.get(2)?;
    if !is_plain_file_name(&file_name) || bvid.is_empty() || cid <= 0 {
        return Ok(None);
    }

    let page_index: i32 = row.get::<_, i32>(3).unwrap_or(1).max(1);
    let title: String = row.get(4)?;
    let part: String = row.get(5)?;
    let artist: String = row.get(6)?;
    let cover: String = row.get(7)?;
    let duration: i64 = row.get::<_, i64>(8).unwrap_or(0).max(0);
    let quality_id: i32 = row.get(9)?;
    let codec: String = row.get(10)?;
    let bandwidth: i64 = row.get::<_, i64>(11).unwrap_or(0).max(0);
    let size_bytes: i64 = row.get::<_, i64>(12).unwrap_or(0).max(0);
    let cached_at: f64 = row.get::<_, f64>(13).unwrap_or(0.0);

    let file_path = cache_dir.join(&file_name).to_string_lossy().to_string();

    Ok(Some(CachedTrackItem {
        file_name,
        bvid,
        cid,
        page_index,
        title,
        part,
        artist,
        cover,
        duration,
        quality_id,
        codec,
        bandwidth,
        size_bytes,
        cached_at: from_db_timestamp_ms(cached_at),
        file_path,
    }))
}

#[cfg(test)]
mod tests {
    //! 使用沙箱路径验证 Python 库互通、旧表迁移以及歌单、历史与缓存索引的独立读写。

    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    use rusqlite::Connection;

    use super::{LibraryDb, PlaylistError};
    use crate::models::{CachedTrackItem, Page, PlayHistoryItem, PlaylistDirection, Video};

    /// 生成位于系统临时目录下的唯一沙箱目录。
    fn sandbox_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "bilimusic_db_test_{label}_{}_{nanos}",
            std::process::id()
        ))
    }

    /// 构造单分 P 快照，让分 P 编号与 cid、时长均不同，以识别元数据串用。
    fn playlist_track(bvid: &str, cid: i64, page: i32) -> Video {
        let duration = i64::from(page) * 30;
        Video {
            bvid: bvid.to_owned(),
            aid: 40,
            title: "测试合集".into(),
            pic: "https://example.com/cover.jpg".into(),
            owner_name: "作者".into(),
            owner_mid: 9,
            duration,
            pages: vec![Page {
                cid,
                page,
                part: format!("第{page}首"),
                duration,
            }],
        }
    }

    /// 同视频不同分 P 和同 cid 不同视频必须独立，移除、调序和重启后保持原始分 P 数据。
    #[test]
    fn playlist_preserves_track_identity_and_order_across_restarts() {
        use PlaylistDirection::{Down, Up};

        let root = sandbox_dir("playlist_order");
        let path = root.join("library.db");
        let db = LibraryDb::open_at(path.clone()).unwrap();
        let first = playlist_track("BV1a", 101, 1);
        let second = playlist_track("BV1a", 102, 2);
        let other = playlist_track("BV1b", 101, 3);
        let mut with_total = second.clone();
        with_total.duration = 3600;
        let list = db
            .create_playlist("  通勤  ", &[first.clone(), with_total, first.clone()])
            .unwrap();
        assert_eq!((list.name.as_str(), list.track_count), ("通勤", 2));
        let id = list.id;
        assert_eq!(
            db.add_playlist_tracks(id, &[second.clone(), other.clone()]),
            Ok(1)
        );
        assert_eq!(
            db.add_playlist_tracks(id, std::slice::from_ref(&first)),
            Ok(0)
        );
        assert_eq!(
            db.get_playlist_tracks(id).unwrap(),
            [first.clone(), second.clone(), other.clone()]
        );
        db.remove_playlist_track(id, "BV1a", 101).unwrap();
        assert_eq!(
            db.remove_playlist_track(id, "BV1a", 101),
            Err(PlaylistError::MissingTrack)
        );
        db.move_playlist_track(id, "BV1b", 101, Up).unwrap();
        db.move_playlist_track(id, "BV1b", 101, Up).unwrap();
        assert_eq!(
            db.get_playlist_tracks(id).unwrap(),
            [other.clone(), second.clone()]
        );
        db.move_playlist_track(id, "BV1b", 101, Down).unwrap();
        db.move_playlist_track(id, "BV1b", 101, Down).unwrap();
        db.rename_playlist(id, "  夜间  ").unwrap();
        drop(db);

        let db = LibraryDb::open_at(path).unwrap();
        let summaries = db.list_playlists().unwrap();
        assert_eq!(summaries.len(), 1);
        assert_eq!(summaries[0].name, "夜间");
        assert_eq!(summaries[0].track_count, 2);
        assert_eq!(db.get_playlist_tracks(id).unwrap(), [second, other]);
        drop(db);
        std::fs::remove_dir_all(root).unwrap();
    }

    /// 名称校验与唯一约束覆盖新建和改名，任何无效分 P 都必须回滚整批操作。
    #[test]
    fn playlist_validates_names_and_rolls_back_invalid_batches() {
        use PlaylistError::{DuplicateName, InvalidName, InvalidTrack};

        let root = sandbox_dir("playlist_validation");
        let db = LibraryDb::open_at(root.join("library.db")).unwrap();
        assert_eq!(db.create_playlist("　 ", &[]), Err(InvalidName));
        assert_eq!(db.create_playlist(&"歌".repeat(61), &[]), Err(InvalidName));
        let empty = db.create_playlist(&"歌".repeat(60), &[]).unwrap();
        assert_eq!(empty.track_count, 0);
        let list = db.create_playlist("我的", &[]).unwrap();
        assert_eq!(db.create_playlist(" 我的 ", &[]), Err(DuplicateName));
        assert_eq!(db.rename_playlist(empty.id, " 我的 "), Err(DuplicateName));
        assert_eq!(db.rename_playlist(empty.id, "一\n二"), Err(InvalidName));

        let valid = playlist_track("BV1a", 101, 1);
        let mut missing = valid.clone();
        missing.pages.clear();
        let mut multiple = valid.clone();
        multiple
            .pages
            .push(playlist_track("BV1a", 102, 2).pages.remove(0));
        let mut negative = valid.clone();
        negative.pages[0].duration = -1;
        for invalid in [
            missing,
            multiple,
            negative,
            playlist_track("", 101, 1),
            playlist_track(" BV1a ", 101, 1),
            playlist_track("BV1a", 0, 1),
            playlist_track("BV1a", 102, 0),
        ] {
            let batch = [valid.clone(), invalid];
            assert_eq!(db.create_playlist("整批新增", &batch), Err(InvalidTrack));
            assert_eq!(db.add_playlist_tracks(list.id, &batch), Err(InvalidTrack));
        }
        assert!(db.get_playlist_tracks(list.id).unwrap().is_empty());
        assert_eq!(db.list_playlists().unwrap(), [list, empty]);
        drop(db);
        std::fs::remove_dir_all(root).unwrap();
    }

    /// 删除只级联目标成员，迟到的追加操作不能落在其他同名歌单上。
    #[test]
    fn playlist_deletion_is_scoped_and_does_not_reuse_ids() {
        let root = sandbox_dir("playlist_delete");
        let db = LibraryDb::open_at(root.join("library.db")).unwrap();
        let tracks = [playlist_track("BV1a", 101, 1)];
        let keep = db.create_playlist("保留", &tracks).unwrap();
        let deleted = db.create_playlist("重建", &tracks).unwrap().id;
        db.delete_playlist(deleted).unwrap();
        let new = db.create_playlist("重建", &[]).unwrap();
        assert_ne!(new.id, deleted);
        assert_eq!(
            db.get_playlist_tracks(deleted),
            Err(PlaylistError::MissingPlaylist)
        );
        assert_eq!(
            db.add_playlist_tracks(deleted, &tracks),
            Err(PlaylistError::MissingPlaylist)
        );
        assert_eq!(db.get_playlist_tracks(keep.id).unwrap(), tracks);
        assert_eq!(db.list_playlists().unwrap(), [new, keep]);
        let rows: usize = db
            .conn
            .lock()
            .unwrap()
            .query_row("SELECT COUNT(*) FROM local_playlist_tracks", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(rows, 1);
        drop(db);
        std::fs::remove_dir_all(root).unwrap();
    }

    /// Rust 版必须无损读写 Python 版已创建的曲库，增删本机歌单也不得影响历史和缓存。
    #[test]
    fn interoperates_with_python_library_schema() {
        let root = sandbox_dir("py_compat");
        std::fs::create_dir_all(&root).unwrap();
        let db_path = root.join("library.db");
        let cache_dir = root.join("cache");
        std::fs::create_dir_all(&cache_dir).unwrap();

        // 模拟Python版建库并写入一条缓存索引与一条播放历史
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(
                "CREATE TABLE cached_tracks (
                    file_name TEXT PRIMARY KEY, bvid TEXT NOT NULL DEFAULT '',
                    cid INTEGER NOT NULL DEFAULT 0, quality_id INTEGER NOT NULL DEFAULT 0,
                    codec TEXT NOT NULL DEFAULT '', bandwidth INTEGER NOT NULL DEFAULT 0,
                    title TEXT NOT NULL DEFAULT '', author TEXT NOT NULL DEFAULT '',
                    page_index INTEGER NOT NULL DEFAULT 1, page_title TEXT NOT NULL DEFAULT '',
                    multipart INTEGER NOT NULL DEFAULT 0, duration INTEGER NOT NULL DEFAULT 0,
                    cover_url TEXT NOT NULL DEFAULT '', size_bytes INTEGER NOT NULL DEFAULT 0,
                    cached_at REAL NOT NULL DEFAULT 0
                );
                INSERT INTO cached_tracks VALUES (
                    'py001.m4a', 'BV1py', 1001, 30280, 'mp4a.40.2', 192000,
                    '晴天', '周杰伦', 1, 'P1 晴天', 1, 269, 'https://img/a.jpg', 4096, 1700000000.0
                );
                CREATE TABLE play_history (
                    bvid TEXT NOT NULL, cid INTEGER NOT NULL, page_index INTEGER NOT NULL DEFAULT 1,
                    title TEXT NOT NULL DEFAULT '', author TEXT NOT NULL DEFAULT '',
                    page_title TEXT NOT NULL DEFAULT '', multipart INTEGER NOT NULL DEFAULT 0,
                    duration INTEGER NOT NULL DEFAULT 0, cover_url TEXT NOT NULL DEFAULT '',
                    played_at REAL NOT NULL DEFAULT 0, PRIMARY KEY (bvid, cid)
                );
                INSERT INTO play_history VALUES (
                    'BV1py', 1001, 1, '晴天', '周杰伦', 'P1 晴天', 1, 269, 'https://img/a.jpg', 1700000100.0
                );
                CREATE TABLE search_history (keyword TEXT PRIMARY KEY NOT NULL, searched_at REAL NOT NULL DEFAULT 0);
                INSERT INTO search_history VALUES ('周杰伦', 1700000200.0);",
            )
            .unwrap();
        }
        std::fs::write(cache_dir.join("py001.m4a"), b"AUDIO").unwrap();

        let db = LibraryDb::open_at(db_path).unwrap();
        let cached = db.get_cached_tracks(&cache_dir).unwrap();
        assert_eq!(cached.len(), 1);
        assert_eq!(cached[0].file_name, "py001.m4a");
        assert_eq!(cached[0].artist, "周杰伦");
        assert_eq!(cached[0].cached_at, 1_700_000_000_000);

        // 重复写入相同file_name时首次cached_at必须保持不变
        let mut updated = cached[0].clone();
        updated.cached_at = 1_800_000_000_000;
        db.record_cache_index(&updated).unwrap();
        let cached_after = db.get_cached_tracks(&cache_dir).unwrap();
        assert_eq!(cached_after[0].cached_at, 1_700_000_000_000);

        // 索引反查应命中真实磁盘文件
        let found = db
            .find_cached_track("BV1py", 1001, None, &cache_dir)
            .unwrap()
            .unwrap();
        assert_eq!(found.file_name, "py001.m4a");

        // 播放历史与搜索历史均应无损读取
        let history = db.get_play_history().unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].played_at, 1_700_000_100_000);
        assert_eq!(db.get_search_history().unwrap(), vec!["周杰伦"]);

        // 已有曲库首次打开即可使用歌单，删除同一分 P 所在的歌单不会删掉原始索引或文件。
        assert!(db.list_playlists().unwrap().is_empty());
        let playlist = db
            .create_playlist("歌单", &[playlist_track("BV1py", 1001, 1)])
            .unwrap();
        db.delete_playlist(playlist.id).unwrap();
        assert_eq!(db.get_play_history().unwrap(), history);
        assert_eq!(db.get_cached_tracks(&cache_dir).unwrap(), cached_after);
        assert!(cache_dir.join("py001.m4a").exists());

        let _ = std::fs::remove_dir_all(&root);
    }

    /// 初版Rust迁移创建的旧列结构必须在打开时自动迁移且数据不丢失。
    #[test]
    fn migrates_legacy_rust_schema_cleanly() {
        let root = sandbox_dir("legacy_rust");
        std::fs::create_dir_all(&root).unwrap();
        let db_path = root.join("library.db");
        let cache_dir = root.join("cache");
        std::fs::create_dir_all(&cache_dir).unwrap();

        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(
                "CREATE TABLE cached_tracks (
                    bvid TEXT NOT NULL, cid INTEGER NOT NULL, title TEXT NOT NULL,
                    part TEXT NOT NULL, artist TEXT NOT NULL, cover TEXT NOT NULL,
                    duration INTEGER NOT NULL, quality_id INTEGER NOT NULL,
                    size_bytes INTEGER NOT NULL, cached_at INTEGER NOT NULL,
                    file_path TEXT NOT NULL, PRIMARY KEY (bvid, cid, quality_id)
                );
                INSERT INTO cached_tracks VALUES (
                    'BV1old', 88, '老曲目', '第一P', '老UP', 'https://c', 200, 30280,
                    2048, 1700000000000, 'C:/tmp/BV1old_88_30280.m4a'
                );
                CREATE TABLE play_history (
                    bvid TEXT NOT NULL, cid INTEGER NOT NULL, title TEXT NOT NULL,
                    part TEXT NOT NULL, artist TEXT NOT NULL, cover TEXT NOT NULL,
                    duration INTEGER NOT NULL, played_at INTEGER NOT NULL,
                    PRIMARY KEY (bvid, cid)
                );
                INSERT INTO play_history VALUES (
                    'BV1old', 88, '老曲目', '第一P', '老UP', 'https://c', 200, 1700000500000
                );",
            )
            .unwrap();
        }

        let db = LibraryDb::open_at(db_path).unwrap();
        let tracks = db.get_cached_tracks(&cache_dir).unwrap();
        assert_eq!(tracks.len(), 1);
        assert_eq!(tracks[0].file_name, "BV1old_88_30280.m4a");
        assert_eq!(tracks[0].artist, "老UP");

        let history = db.get_play_history().unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].artist, "老UP");
        assert_eq!(history[0].part, "第一P");

        let _ = std::fs::remove_dir_all(&root);
    }

    /// 搜索历史、播放历史裁剪、单条删除与索引prune必须准确生效。
    #[test]
    fn enforces_limits_prune_and_removals() {
        let root = sandbox_dir("ops");
        let db = LibraryDb::open_at(root.join("library.db")).unwrap();
        let cache_dir = root.join("cache");
        std::fs::create_dir_all(&cache_dir).unwrap();

        // 搜索历史忽略空串、去重置顶、支持单条删除与清空
        db.record_search("   ").unwrap();
        db.record_search("关键词A").unwrap();
        db.record_search("关键词B").unwrap();
        db.record_search("关键词A").unwrap();
        assert_eq!(db.get_search_history().unwrap(), vec!["关键词A", "关键词B"]);
        assert!(db.remove_search_history("关键词A").unwrap());
        assert_eq!(db.get_search_history().unwrap(), vec!["关键词B"]);
        db.clear_search_history().unwrap();
        assert!(db.get_search_history().unwrap().is_empty());

        // 播放历史按(bvid, cid)去重
        db.record_play_history(&PlayHistoryItem {
            bvid: "BV1a".into(),
            cid: 1,
            page_index: 1,
            title: "歌1".into(),
            part: "P1".into(),
            artist: "UP".into(),
            cover: String::new(),
            duration: 100,
            played_at: 1_700_000_001_000,
        })
        .unwrap();
        db.record_play_history(&PlayHistoryItem {
            bvid: "BV1a".into(),
            cid: 1,
            page_index: 1,
            title: "歌1-更新".into(),
            part: "P1".into(),
            artist: "UP".into(),
            cover: String::new(),
            duration: 100,
            played_at: 1_700_000_002_000,
        })
        .unwrap();
        let h = db.get_play_history().unwrap();
        assert_eq!(h.len(), 1);
        assert_eq!(h[0].title, "歌1-更新");

        // 历史上限由配置注入，写入时也回收超限记录。
        let limited = db.clone().with_history_limit(1);
        let mut next = h[0].clone();
        next.cid = 2;
        next.played_at += 1000;
        limited.record_play_history(&next).unwrap();
        assert_eq!(db.get_play_history().unwrap(), vec![next]);

        // 缓存索引非法路径必须拒绝，prune只保留存活文件
        assert!(db
            .record_cache_index(&CachedTrackItem {
                file_name: "../evil.m4a".into(),
                bvid: "BV1x".into(),
                cid: 1,
                page_index: 1,
                title: "坏路径".into(),
                part: String::new(),
                artist: String::new(),
                cover: String::new(),
                duration: 10,
                quality_id: 30280,
                codec: "mp4a.40.2".into(),
                bandwidth: 192_000,
                size_bytes: 100,
                cached_at: 1_700_000_000_000,
                file_path: String::new(),
            })
            .is_err());

        for name in ["keep.m4a", "gone.m4a"] {
            db.record_cache_index(&CachedTrackItem {
                file_name: name.into(),
                bvid: "BV1ok".into(),
                cid: if name == "keep.m4a" { 1 } else { 2 },
                page_index: 1,
                title: name.into(),
                part: String::new(),
                artist: String::new(),
                cover: String::new(),
                duration: 60,
                quality_id: 30280,
                codec: "mp4a.40.2".into(),
                bandwidth: 192_000,
                size_bytes: 100,
                cached_at: 1_700_000_000_000,
                file_path: String::new(),
            })
            .unwrap();
        }
        let pruned = db.prune_cached_tracks(&["keep.m4a".to_string()]).unwrap();
        assert_eq!(pruned, 1);
        let remaining = db.get_cached_tracks(&cache_dir).unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].file_name, "keep.m4a");

        let _ = std::fs::remove_dir_all(&root);
    }
}
