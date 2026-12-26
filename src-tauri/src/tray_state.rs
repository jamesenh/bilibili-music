//! 只从播放器的最小快照生成系统菜单文案，避免依赖窗口句柄或接触音频路径。

use serde::Deserialize;

/// 托盘只需要对人可读的曲目信息和操作状态，不传缓存地址、封面或账号信息。
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrayPlayback {
    /// 已选分 P 的标题，尚未选曲时为空。
    pub title: String,
    /// 当前分 P 的作者，无记录时为空。
    pub artist: String,
    /// 正在发声或静音播放时为真。
    pub playing: bool,
    /// 解析期间不允许重复点播，仍可切换曲目。
    pub resolving: bool,
    /// 已有当前曲目或排队待播项时为真。
    pub has_tracks: bool,
    /// 主动静音或滑块降至零时提供恢复入口。
    pub muted: bool,
    /// 音量百分比，显示时限制在 0 至 100。
    pub volume: u8,
}

impl TrayPlayback {
    /// 合并状态、曲名和作者。Windows 提示最多容纳 127 个 UTF-16 单元，按字符截断给应用名留空。
    pub fn summary(&self) -> String {
        if self.resolving {
            // 补详情期间仓库仍可能持有上一首，避免把旧标题误当作待播放曲目。
            return "正在加载音频…".into();
        }
        if self.title.trim().is_empty() {
            return if self.has_tracks {
                "等待播放"
            } else {
                "队列为空"
            }
            .into();
        }
        let status = if self.playing {
            "正在播放"
        } else {
            "已暂停"
        };
        let mut text = format!("{status} · {}", self.title.trim());
        if !self.artist.trim().is_empty() {
            text.push_str(" — ");
            text.push_str(self.artist.trim());
        }
        // 原生菜单用制表符分隔快捷键，内嵌 NUL 和换行也不能直接交给系统。
        let mut chars = text.chars().map(|c| if c.is_control() { ' ' } else { c });
        let mut result: String = chars.by_ref().take(48).collect();
        if chars.next().is_some() {
            result.push('…');
        }
        result
    }
}

#[cfg(test)]
mod tests {
    //! 使用固定 IPC 样本验证状态切换、分 P 展示和系统菜单长度上限。
    use super::*;

    /// 验证前端驼峰字段、空队列及切歌过渡文案。
    #[test]
    fn summary_tracks_playback_and_hides_stale_metadata() {
        let mut state: TrayPlayback = serde_json::from_value(serde_json::json!({
            "title": "", "artist": "", "playing": false, "resolving": false,
            "hasTracks": false, "muted": false, "volume": 70
        }))
        .unwrap();
        assert_eq!(state.summary(), "队列为空");
        state.has_tracks = true;
        assert_eq!(state.summary(), "等待播放");
        state.title = " 第二首 ".into();
        state.artist = "作者".into();
        assert_eq!(state.summary(), "已暂停 · 第二首 — 作者");
        state.playing = true;
        assert_eq!(state.summary(), "正在播放 · 第二首 — 作者");
        state.resolving = true;
        assert_eq!(state.summary(), "正在加载音频…");
        state.resolving = false;
        state.title = format!("曲\t名\0\n{}", "🎵".repeat(130));
        let summary = state.summary();
        assert!(!summary.contains(char::is_control));
        assert!(summary.ends_with("🎵…"));
        assert!(format!("BiliMusic · {summary}").encode_utf16().count() <= 127);
    }
}
