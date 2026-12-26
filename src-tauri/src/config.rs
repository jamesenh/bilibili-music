//! 在旧版 JSON 中独立合并播放、收藏夹显示和云存储自动缓存偏好，原子写入并保留其他字段。

use std::{collections::HashSet, fs, io::Write, ops::RangeInclusive, path::PathBuf, sync::Mutex};

use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// 账号与收藏夹编号需由前端的 number 精确表示，避免舍入后误用其他账号或收藏夹的设置。
const VALID_ID: RangeInclusive<i64> = 1..=9_007_199_254_740_991;

/// 前端使用百分比音量、毫秒位置和当前分P的cid；不保存整条队列。
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Preferences {
    pub volume: u8,
    pub muted: bool,
    pub play_mode: String,
    pub quality: i32,
    pub last_bvid: String,
    pub last_cid: i64,
    pub last_position_ms: u64,
}

/// 同一进程内所有偏好共用写锁，避免播放进度自动保存覆盖刚修改的收藏夹设置。
pub struct Config {
    /// 与曲库同目录的配置文件，测试使用独立路径。
    path: PathBuf,
    /// 保护从读取旧文件到原子替换的完整过程。
    lock: Mutex<()>,
}

/// 优先使用本账号的隐藏列表，只有未设置过的账号才继承旧版全局列表。
///
/// 读写前均检查容器类型，避免把损坏的映射当作空配置覆盖其他账号。
fn hidden_fav_ids(config: &Value, mid: i64) -> Result<&[Value]> {
    anyhow::ensure!(VALID_ID.contains(&mid), "账号编号无效");
    if let Some(accounts) = config.get("fav_hidden_ids_by_mid") {
        anyhow::ensure!(accounts.is_object(), "收藏夹显示设置格式无效");
    }
    match config["fav_hidden_ids_by_mid"]
        .get(mid.to_string())
        .or_else(|| config.get("fav_hidden_ids"))
    {
        None => Ok(&[]),
        Some(Value::Array(ids)) => Ok(ids),
        _ => Err(anyhow!("收藏夹隐藏列表格式无效")),
    }
}

impl Config {
    /// 使用曲库同目录的配置路径，测试可独立注入。
    pub fn new(path: PathBuf) -> Self {
        Self {
            path,
            lock: Mutex::new(()),
        }
    }

    /// 文件不存在时返回空对象，损坏时不允许静默覆盖旧配置。
    fn read(&self) -> Result<Value> {
        match fs::read(&self.path) {
            Ok(data) => {
                let value: Value = serde_json::from_slice(&data)?;
                anyhow::ensure!(value.is_object(), "配置文件格式无效");
                Ok(value)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(json!({})),
            Err(e) => Err(e.into()),
        }
    }

    /// 沿用原版的历史条数范围，损坏配置回退到200条。
    pub fn history_limit(&self) -> i64 {
        self.read().unwrap_or_default()["history_limit"]
            .as_i64()
            .filter(|n| *n > 0)
            .unwrap_or(200)
            .min(2000)
    }

    /// 读取本地日志级别，不向界面暴露整个配置文件。
    pub fn log_level(&self) -> String {
        self.read().unwrap_or_default()["log_level"]
            .as_str()
            .unwrap_or("INFO")
            .to_uppercase()
    }

    /// 加载兼容字段；历史文件里无效的单个值不影响其余偏好。
    pub fn load(&self) -> Preferences {
        let v = self.read().unwrap_or_default();
        Preferences {
            volume: v["volume"].as_i64().unwrap_or(80).clamp(0, 100) as u8,
            muted: v["muted"].as_bool().unwrap_or(false),
            play_mode: match v["play_mode"].as_str() {
                Some("repeat_one") => "single_loop",
                Some("repeat_all") => "list_loop",
                Some("shuffle") => "shuffle",
                Some("sequence") => "sequence",
                _ => "list_loop",
            }
            .into(),
            quality: match v["quality"].as_i64() {
                Some(q @ (30216 | 30232 | 30280)) => q as i32,
                _ => 30280,
            },
            last_bvid: v["last_bvid"].as_str().unwrap_or_default().to_string(),
            last_cid: v["last_cid"].as_i64().unwrap_or(0).max(0),
            last_position_ms: v["last_position_ms"].as_u64().unwrap_or(0),
        }
    }

    /// 只合并播放器拥有的字段，旧的播放快照不携带也不覆盖收藏夹显示设置。
    pub fn save(&self, p: Preferences) -> Result<()> {
        let mode = match p.play_mode.as_str() {
            "list_loop" => "repeat_all",
            "single_loop" => "repeat_one",
            "sequence" => "sequence",
            "shuffle" => "shuffle",
            _ => return Err(anyhow!("无效播放模式")),
        };
        self.update(|v| {
            v["volume"] = json!(p.volume.min(100));
            v["muted"] = json!(p.muted);
            v["play_mode"] = json!(mode);
            v["quality"] = json!(p.quality);
            v["last_bvid"] = json!(p.last_bvid);
            v["last_cid"] = json!(p.last_cid);
            v["last_position_ms"] = json!(p.last_position_ms);
            Ok(())
        })
    }

    /// 读取指定账号在本机隐藏的收藏夹编号，跳过旧配置中的无效项与重复项。
    ///
    /// # Errors
    /// 账号编号无效、文件不可读或配置结构损坏时返回错误。
    pub fn load_hidden_fav_folders(&self, mid: i64) -> Result<Vec<i64>> {
        let config = self.read()?;
        let mut seen = HashSet::new();
        Ok(hidden_fav_ids(&config, mid)?
            .iter()
            .filter_map(Value::as_i64)
            .filter(|id| VALID_ID.contains(id) && seen.insert(*id))
            .collect())
    }

    /// 按账号保存去重后的隐藏编号，显式空数组表示全部显示，避免重新继承旧版隐藏列表。
    ///
    /// # Errors
    /// 编号无效、配置结构损坏或磁盘操作失败时拒绝整次更新。
    pub fn save_hidden_fav_folders(&self, mid: i64, mut hidden_ids: Vec<i64>) -> Result<()> {
        anyhow::ensure!(
            hidden_ids.iter().all(|id| VALID_ID.contains(id)),
            "收藏夹编号无效"
        );
        let mut seen = HashSet::new();
        hidden_ids.retain(|id| seen.insert(*id));
        self.update(|v| {
            hidden_fav_ids(v, mid)?;
            v["fav_hidden_ids_by_mid"][mid.to_string()] = json!(hidden_ids);
            Ok(())
        })
    }

    /// 读取此设备为特定云存储目录明确开启的选项，缺失或损坏必须默认关闭。
    pub fn cloud_auto_cache(&self, destination: &str) -> bool {
        self.read()
            .is_ok_and(|v| v["cloud_auto_cache"][destination].as_bool() == Some(true))
    }

    /// 只保存目标目录摘要和布尔值，禁止将密钥或歌单内容作为本地偏好。
    ///
    /// # Errors
    /// 配置或云存储映射损坏时拒绝覆盖，保留原文件。
    pub fn save_cloud_auto_cache(&self, destination: &str, enabled: bool) -> Result<()> {
        self.update(|v| {
            anyhow::ensure!(
                v.get("cloud_auto_cache").is_none_or(Value::is_object),
                "云存储设置格式无效"
            );
            v["cloud_auto_cache"][destination] = json!(enabled);
            Ok(())
        })
    }

    /// 在同一把锁内读取最新配置并应用本次修改，同目录原子替换失败时保留原文件。
    fn update(&self, change: impl FnOnce(&mut Value) -> Result<()>) -> Result<()> {
        let _guard = self.lock.lock().map_err(|_| anyhow!("配置锁损坏"))?;
        let mut v = self.read()?;
        change(&mut v)?;
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent)?;
        }
        let part = self
            .path
            .with_extension(format!("json.{}.part", std::process::id()));
        let result = (|| -> Result<()> {
            let mut f = fs::File::create(&part)?;
            serde_json::to_writer_pretty(&mut f, &v)?;
            f.write_all(b"\n")?;
            f.sync_all()?;
            drop(f);
            fs::rename(&part, &self.path)?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(part);
        }
        result
    }
}

#[cfg(test)]
mod tests {
    //! 验证双向兼容、字段校验及坏配置保护。
    use super::*;

    /// 每个用例使用单独的临时配置文件，避免并发测试或用户本地设置干扰结果。
    fn folder_config(case: &str) -> Config {
        Config::new(std::env::temp_dir().join(format!(
            "bili_fav_config_{case}_{}_{}.json",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        )))
    }

    /// 账号首次使用继承旧列表，主动恢复全部显示后不再回退，播放器保存旧快照也不丢失选择。
    #[test]
    fn hidden_folders_are_scoped_to_mid_and_preserve_legacy_settings() {
        let cfg = folder_config("accounts");
        assert!(cfg.load_hidden_fav_folders(37).unwrap().is_empty());
        let legacy = json!([7, 3, 7, 0, -1, "9", null, 9007199254740992_i64]);
        fs::write(
            &cfg.path,
            json!({"fav_hidden_ids": legacy, "volume": 42, "history_limit": 77}).to_string(),
        )
        .unwrap();
        assert_eq!(cfg.load_hidden_fav_folders(37).unwrap(), [7, 3]);
        let mut playback = cfg.load();
        cfg.save_hidden_fav_folders(37, vec![9, 5, 9]).unwrap();
        assert_eq!(cfg.load_hidden_fav_folders(42).unwrap(), [7, 3]);
        cfg.save_hidden_fav_folders(42, vec![]).unwrap();
        assert_eq!(cfg.load(), playback);
        playback.last_position_ms = 4700;
        cfg.save(playback.clone()).unwrap();
        let reopened = Config::new(cfg.path.clone());
        assert_eq!(reopened.load_hidden_fav_folders(37).unwrap(), [9, 5]);
        assert!(reopened.load_hidden_fav_folders(42).unwrap().is_empty());
        assert_eq!(reopened.load(), playback);
        assert_eq!(reopened.history_limit(), 77);
        let data = reopened.read().unwrap();
        assert_eq!(data["fav_hidden_ids"], legacy);
        assert_eq!(
            data["fav_hidden_ids_by_mid"],
            json!({"37": [9, 5], "42": []})
        );
        fs::remove_file(cfg.path).unwrap();
    }

    /// 无效编号与错误的配置结构均不允许部分保存，也不能改写原文件。
    #[test]
    fn hidden_folders_reject_invalid_ids_and_damaged_config() {
        let cfg = folder_config("invalid");
        cfg.save_hidden_fav_folders(37, vec![8]).unwrap();
        let original = fs::read(&cfg.path).unwrap();
        for id in [0, -1, 9_007_199_254_740_992] {
            assert!(cfg.load_hidden_fav_folders(id).is_err());
            assert!(cfg.save_hidden_fav_folders(id, vec![5]).is_err());
            assert!(cfg.save_hidden_fav_folders(37, vec![5, id]).is_err());
            assert_eq!(fs::read(&cfg.path).unwrap(), original);
        }
        for broken in [
            "{",
            "[]",
            r#"{"fav_hidden_ids_by_mid":[]}"#,
            r#"{"fav_hidden_ids_by_mid":{"37":false}}"#,
            r#"{"fav_hidden_ids":"bad"}"#,
        ] {
            fs::write(&cfg.path, broken).unwrap();
            assert!(cfg.load_hidden_fav_folders(37).is_err());
            assert!(cfg.save_hidden_fav_folders(37, vec![]).is_err());
            assert_eq!(fs::read_to_string(&cfg.path).unwrap(), broken);
        }
        fs::remove_file(cfg.path).unwrap();
    }

    /// 写回播放器设置保留原版字段，损坏的配置只读回退。
    #[test]
    fn merges_python_preferences_and_preserves_invalid_file() {
        let path = std::env::temp_dir().join(format!("bili_config_{}.json", std::process::id()));
        let cfg = Config::new(path.clone());
        fs::write(
            &path,
            br#"{"volume":123,"history_limit":5000,"play_mode":"repeat_one","fav_hidden_ids":[7]}"#,
        )
        .unwrap();
        let mut p = cfg.load();
        assert_eq!(
            (p.volume, p.play_mode.as_str(), cfg.history_limit()),
            (100, "single_loop", 2000)
        );
        p.muted = true;
        p.quality = 30216;
        p.last_cid = 89;
        p.last_bvid = "BVlocal".into();
        p.last_position_ms = 15700;
        cfg.save(p.clone()).unwrap();
        assert_eq!(cfg.load(), p);
        assert_eq!(cfg.read().unwrap()["fav_hidden_ids"], json!([7]));
        fs::write(&path, b"{").unwrap();
        assert_eq!(cfg.load().volume, 80);
        assert!(cfg.save(p).is_err());
        assert_eq!(fs::read(&path).unwrap(), b"{");
        fs::remove_file(path).unwrap();
    }
}
