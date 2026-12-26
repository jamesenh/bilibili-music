//! 持久化本机歌单的成员与顺序，按分 P 保存可独立点播的快照，避免清理历史或缓存后丢歌。

use std::sync::MutexGuard;

use rusqlite::{params, Connection, OptionalExtension, Transaction, TransactionBehavior};

use super::LibraryDb;
use crate::models::{Page, PlaylistDirection, PlaylistSummary, Video};

/// 区分可修正的输入错误、已过期的操作目标和本地存储故障。
#[derive(Debug, PartialEq, Eq)]
pub enum PlaylistError {
    /// 名称为空、超过 60 个字符或包含控制字符。
    InvalidName,
    /// 已有完全同名的本机歌单。
    DuplicateName,
    /// 歌单不存在，可能已在另一个窗口中删除。
    MissingPlaylist,
    /// 曲目不在目标歌单中。
    MissingTrack,
    /// 输入缺少唯一、有效的分 P。
    InvalidTrack,
    /// 曲库锁或 SQLite 操作异常。
    Storage,
}

impl From<rusqlite::Error> for PlaylistError {
    /// 名称是唯一的 UNIQUE 约束，曲目主键冲突由追加语句单独处理。
    fn from(error: rusqlite::Error) -> Self {
        match error {
            rusqlite::Error::SqliteFailure(code, _)
                if code.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE =>
            {
                Self::DuplicateName
            }
            _ => Self::Storage,
        }
    }
}

/// 统一校验新建与改名输入，按 Unicode 字符计数，中文名称不按 UTF-8 字节计长。
fn playlist_name(name: &str) -> Result<&str, PlaylistError> {
    let name = name.trim();
    if name.is_empty() || name.chars().count() > 60 || name.contains(char::is_control) {
        return Err(PlaylistError::InvalidName);
    }
    Ok(name)
}

/// 在事务内区分空歌单与已被删除的歌单，后者不允许继续追加。
fn require_playlist(tx: &Transaction<'_>, playlist_id: i64) -> Result<(), PlaylistError> {
    let exists: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM local_playlists WHERE id = ?1)",
        [playlist_id],
        |row| row.get(0),
    )?;
    if !exists {
        return Err(PlaylistError::MissingPlaylist);
    }
    Ok(())
}

/// 从现有末尾按传入顺序追加，忽略同一歌单内的重复分 P，返回实际新增数。
/// 任一曲目无效或写入失败时由外层事务回滚，避免只保存合集的一部分。
fn append_tracks(
    tx: &Transaction<'_>,
    playlist_id: i64,
    tracks: &[Video],
) -> Result<usize, PlaylistError> {
    let mut position: i64 = tx.query_row(
        "SELECT COALESCE(MAX(position), 0) FROM local_playlist_tracks WHERE playlist_id = ?1",
        [playlist_id],
        |row| row.get(0),
    )?;
    let mut insert = tx.prepare(
        "INSERT INTO local_playlist_tracks
            (playlist_id, bvid, cid, position, aid, title, cover_url, author, owner_mid,
             page_number, page_title, duration)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)
         ON CONFLICT(playlist_id, bvid, cid) DO NOTHING",
    )?;
    let mut added = 0;
    for video in tracks {
        let [page] = video.pages.as_slice() else {
            return Err(PlaylistError::InvalidTrack);
        };
        if video.bvid.is_empty()
            || video.bvid.trim() != video.bvid
            || page.cid <= 0
            || page.page < 1
            || page.duration < 0
        {
            return Err(PlaylistError::InvalidTrack);
        }
        // 只采用分 P 自身的序号与时长，外层 Video 可能仍带着完整合集的总秒数。
        position += 1;
        added += insert.execute(params![
            playlist_id,
            video.bvid,
            page.cid,
            position,
            video.aid,
            video.title,
            video.pic,
            video.owner_name,
            video.owner_mid,
            page.page,
            page.part,
            page.duration,
        ])?;
    }
    Ok(added)
}

impl LibraryDb {
    /// 复用曲库连接，歌单命令从阻塞线程池进入，避免在渲染线程等待 SQLite 锁。
    fn playlist_connection(&self) -> Result<MutexGuard<'_, Connection>, PlaylistError> {
        self.conn.lock().map_err(|_| PlaylistError::Storage)
    }

    /// 按新建在前列出歌单和曲目数，空歌单也保留在侧栏；读库失败返回存储错误。
    pub fn list_playlists(&self) -> Result<Vec<PlaylistSummary>, PlaylistError> {
        let conn = self.playlist_connection()?;
        let mut stmt = conn.prepare(
            "SELECT p.id, p.name, COUNT(t.playlist_id)
             FROM local_playlists p LEFT JOIN local_playlist_tracks t ON p.id = t.playlist_id
             GROUP BY p.id ORDER BY p.id DESC",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(PlaylistSummary {
                id: row.get(0)?,
                name: row.get(1)?,
                track_count: row.get(2)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// 读取指定歌单的有序曲目，每个视频仅含原合集中选定的分 P；目标不存在时返回错误。
    pub fn get_playlist_tracks(&self, playlist_id: i64) -> Result<Vec<Video>, PlaylistError> {
        let mut conn = self.playlist_connection()?;
        let tx = conn.transaction()?;
        require_playlist(&tx, playlist_id)?;
        let mut stmt = tx.prepare(
            "SELECT bvid, aid, title, cover_url, author, owner_mid, cid, page_number, page_title, duration
             FROM local_playlist_tracks WHERE playlist_id = ?1 ORDER BY position",
        )?;
        let rows = stmt.query_map([playlist_id], |row| {
            let duration = row.get(9)?;
            Ok(Video {
                bvid: row.get(0)?,
                aid: row.get(1)?,
                title: row.get(2)?,
                pic: row.get(3)?,
                owner_name: row.get(4)?,
                owner_mid: row.get(5)?,
                duration,
                pages: vec![Page {
                    cid: row.get(6)?,
                    page: row.get(7)?,
                    part: row.get(8)?,
                    duration,
                }],
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// 原子创建歌单及可为空的首批曲目，名称冲突或任一分 P 无效时不留下空歌单。
    pub fn create_playlist(
        &self,
        name: &str,
        tracks: &[Video],
    ) -> Result<PlaylistSummary, PlaylistError> {
        let name = playlist_name(name)?;
        let mut conn = self.playlist_connection()?;
        let tx = conn.transaction()?;
        tx.execute("INSERT INTO local_playlists (name) VALUES (?1)", [name])?;
        let id = tx.last_insert_rowid();
        let track_count = append_tracks(&tx, id, tracks)?;
        tx.commit()?;
        Ok(PlaylistSummary {
            id,
            name: name.to_owned(),
            track_count,
        })
    }

    /// 只更新名称，保留歌单标识与顺序，名称冲突或目标已删除时返回错误。
    pub fn rename_playlist(&self, playlist_id: i64, name: &str) -> Result<(), PlaylistError> {
        let name = playlist_name(name)?;
        if self.playlist_connection()?.execute(
            "UPDATE local_playlists SET name = ?2 WHERE id = ?1",
            params![playlist_id, name],
        )? == 0
        {
            return Err(PlaylistError::MissingPlaylist);
        }
        Ok(())
    }

    /// 删除歌单并级联删除成员，不操作缓存文件和历史；已删除的目标返回错误。
    pub fn delete_playlist(&self, playlist_id: i64) -> Result<(), PlaylistError> {
        if self
            .playlist_connection()?
            .execute("DELETE FROM local_playlists WHERE id = ?1", [playlist_id])?
            == 0
        {
            return Err(PlaylistError::MissingPlaylist);
        }
        Ok(())
    }

    /// 在同一写事务内确认目标并追加曲目，避免其他进程在检查后抢先修改顺序。
    pub fn add_playlist_tracks(
        &self,
        playlist_id: i64,
        tracks: &[Video],
    ) -> Result<usize, PlaylistError> {
        let mut conn = self.playlist_connection()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        require_playlist(&tx, playlist_id)?;
        let added = append_tracks(&tx, playlist_id, tracks)?;
        tx.commit()?;
        Ok(added)
    }

    /// 仅移除指定视频的一个 cid，目标不存在时返回错误，保留其余曲目的相对顺序。
    pub fn remove_playlist_track(
        &self,
        playlist_id: i64,
        bvid: &str,
        cid: i64,
    ) -> Result<(), PlaylistError> {
        if self.playlist_connection()?.execute(
            "DELETE FROM local_playlist_tracks WHERE playlist_id = ?1 AND bvid = ?2 AND cid = ?3",
            params![playlist_id, bvid, cid],
        )? == 0
        {
            return Err(PlaylistError::MissingTrack);
        }
        Ok(())
    }

    /// 以视频和 cid 定位曲目后交换相邻位置，目标不存在返回错误，到达首尾时保持原状。
    pub fn move_playlist_track(
        &self,
        playlist_id: i64,
        bvid: &str,
        cid: i64,
        direction: PlaylistDirection,
    ) -> Result<(), PlaylistError> {
        let mut conn = self.playlist_connection()?;
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current: i64 = tx
            .query_row(
                "SELECT position FROM local_playlist_tracks
                 WHERE playlist_id = ?1 AND bvid = ?2 AND cid = ?3",
                params![playlist_id, bvid, cid],
                |row| row.get(0),
            )
            .optional()?
            .ok_or(PlaylistError::MissingTrack)?;
        // 移除和去重都可能留下空位，按有序索引查找最近的有效位置，不能直接加减一。
        let adjacent = match direction {
            PlaylistDirection::Up => {
                "SELECT MAX(position) FROM local_playlist_tracks
                 WHERE playlist_id = ?1 AND position < ?2"
            }
            PlaylistDirection::Down => {
                "SELECT MIN(position) FROM local_playlist_tracks
                 WHERE playlist_id = ?1 AND position > ?2"
            }
        };
        let other: Option<i64> =
            tx.query_row(adjacent, [playlist_id, current], |row| row.get(0))?;
        if let Some(other) = other {
            tx.execute(
                "UPDATE local_playlist_tracks SET position = CASE position WHEN ?2 THEN ?3 ELSE ?2 END
                 WHERE playlist_id = ?1 AND position IN (?2, ?3)",
                [playlist_id, current, other],
            )?;
        }
        tx.commit()?;
        Ok(())
    }
}
