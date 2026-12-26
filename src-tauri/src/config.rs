//! 保留Python配置中的其他字段，只原子更新桌面播放器拥有的字段。
use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{fs, io::Write, path::PathBuf, sync::Mutex};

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

/// 序列化同一进程的写入，避免同时拖动音量和保存播放位置相互覆盖。
pub struct Config {
    path: PathBuf,
    lock: Mutex<()>,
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

    /// 合并已有字段后同目录原子替换，读写异常时保留原文件并报告错误。
    pub fn save(&self, p: Preferences) -> Result<()> {
        let _guard = self.lock.lock().map_err(|_| anyhow!("配置锁损坏"))?;
        let mut v = self.read()?;
        let mode = match p.play_mode.as_str() {
            "list_loop" => "repeat_all",
            "single_loop" => "repeat_one",
            "sequence" => "sequence",
            "shuffle" => "shuffle",
            _ => return Err(anyhow!("无效播放模式")),
        };
        v["volume"] = json!(p.volume.min(100));
        v["muted"] = json!(p.muted);
        v["play_mode"] = json!(mode);
        v["quality"] = json!(p.quality);
        v["last_bvid"] = json!(p.last_bvid);
        v["last_cid"] = json!(p.last_cid);
        v["last_position_ms"] = json!(p.last_position_ms);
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
