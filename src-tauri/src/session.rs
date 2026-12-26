//! 登录会话（账号凭据）的管理与原子落盘。
//!
//! 延续既有会话格式和凭据保护约束：
//! - 落盘路径默认在配置目录下的 `BiliMusic/session.json`，并支持路径注入供测试隔离；
//! - 写入严格采用同目录 `.part` 临时文件 + 刷盘 + 原子替换，POSIX下在替换前设为 `0o600`；
//! - 退出登录时直接物理删除 `session.json`，删除失败时显式报错不静默吞掉；
//! - 严禁将 `SESSDATA` / `bili_jct` / `refresh_token` 等凭据值写入日志或错误消息。

use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};

/// 与Python版本共用的本地会话文件名，不得纳入版本控制。
pub const SESSION_FILE_NAME: &str = "session.json";

/// 会话数据结构，与Python版 `core.session.Session` 保持字段兼容。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Session {
    #[serde(default)]
    pub cookies: HashMap<String, String>,
    #[serde(default)]
    pub uname: String,
    #[serde(default)]
    pub mid: i64,
    #[serde(default)]
    pub saved_at: f64,
}

impl Session {
    /// 清理空白Cookie键值对并收敛负数字段，防止脏数据落盘。
    pub fn normalized(&self) -> Self {
        let mut cookies = HashMap::new();
        for (name, value) in &self.cookies {
            let k = name.trim();
            let v = value.trim();
            if !k.is_empty() && !v.is_empty() {
                cookies.insert(k.to_string(), v.to_string());
            }
        }
        Self {
            cookies,
            uname: self.uname.clone(),
            mid: self.mid.max(0),
            saved_at: if self.saved_at.is_finite() && self.saved_at > 0.0 {
                self.saved_at
            } else {
                0.0
            },
        }
    }

    /// 判断当前会话是否具备发起鉴权请求的最小凭据（非空 `SESSDATA`）。
    pub fn is_usable(&self) -> bool {
        self.cookies
            .get("SESSDATA")
            .map(|v| !v.trim().is_empty())
            .unwrap_or(false)
    }
}

/// 会话存储管理器，支持默认配置目录或注入沙箱路径。
pub struct SessionStore {
    file_path: PathBuf,
}

impl SessionStore {
    /// 初始化默认会话存储，定位到配置目录下的 `BiliMusic/session.json`。
    ///
    /// # Errors
    /// 系统配置目录不可用时返回错误。
    pub fn new() -> Result<Self> {
        let base_dir = dirs::config_dir()
            .or_else(dirs::data_local_dir)
            .ok_or_else(|| anyhow!("无法定位系统配置目录"))?;

        Ok(Self::with_path(
            base_dir.join("BiliMusic").join(SESSION_FILE_NAME),
        ))
    }

    /// 使用指定文件路径构造会话存储（不立即触碰磁盘，便于测试注入沙箱路径）。
    pub fn with_path(file_path: PathBuf) -> Self {
        Self { file_path }
    }

    /// 获取会话文件完整路径，供界面明示明文保存位置。
    pub fn file_path(&self) -> &Path {
        &self.file_path
    }

    /// 尝试加载既有凭据；文件缺失、损坏或缺少 `SESSDATA` 时返回 `None`。
    pub fn load(&self) -> Option<Session> {
        if !self.file_path.exists() {
            return None;
        }

        let content = std::fs::read_to_string(&self.file_path).ok()?;
        let session: Session = serde_json::from_str(&content).ok()?;
        let cleaned = session.normalized();
        if cleaned.is_usable() {
            Some(cleaned)
        } else {
            None
        }
    }

    /// 将会话凭据原子写入磁盘；POSIX下在重命名之前把临时文件权限收紧到 `0o600`。
    ///
    /// # Errors
    /// 目录创建、JSON序列化、临时文件写入、权限设置或原子替换失败时返回错误，
    /// 并在返回前尽力清理临时 `.part` 文件以免留下凭据残片。
    pub fn save(&self, session: &Session) -> Result<()> {
        if let Some(parent) = self.file_path.parent() {
            std::fs::create_dir_all(parent)?;
        }

        let cleaned = session.normalized();
        let mut json_text = serde_json::to_string_pretty(&cleaned)?;
        json_text.push('\n');

        let part_path = temp_part_path(&self.file_path);

        let write_result: Result<()> = (|| {
            let mut file = open_restricted_temp(&part_path)?;
            file.write_all(json_text.as_bytes())?;
            file.sync_all()?;
            drop(file);

            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&part_path, std::fs::Permissions::from_mode(0o600))?;
            }

            // 同目录重命名支持原子覆盖。若系统因权限或占用拒绝替换，必须保留原会话。
            std::fs::rename(&part_path, &self.file_path)?;
            Ok(())
        })();

        if write_result.is_err() {
            let _ = std::fs::remove_file(&part_path);
        }
        write_result
    }

    /// 删除会话文件（登出）。文件本来就不存在时返回 `Ok(false)`；真实删掉返回 `Ok(true)`。
    ///
    /// # Errors
    /// 文件存在但因占用或权限不足无法删除时返回错误，避免前端误以为登出成功。
    pub fn clear(&self) -> Result<bool> {
        match std::fs::remove_file(&self.file_path) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(anyhow!("删除本地凭据文件失败: {e}")),
        }
    }
}

/// 构造同目录 `.part` 临时路径，保证重命名在同一文件系统内具备原子性。
fn temp_part_path(target: &Path) -> PathBuf {
    let file_name = target
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(SESSION_FILE_NAME);
    target.with_file_name(format!("{file_name}.part"))
}

/// 创建用于写入明文凭据的临时文件，POSIX下创建瞬间即收紧为 `0o600`。
fn open_restricted_temp(path: &Path) -> std::io::Result<std::fs::File> {
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    opts.open(path)
}

/// 将原始Cookie文本（形如 `SESSDATA=xxx; bili_jct=yyy`）解析为键值映射字典。
///
/// 不对值做URL解码，避免破坏已百分号编码的 `SESSDATA`。
pub fn parse_cookie_header(raw: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for part in raw.replace(['\r', '\n'], ";").split(';') {
        let trimmed = part.trim();
        if trimmed.is_empty() || !trimmed.contains('=') {
            continue;
        }
        if let Some((name, value)) = trimmed.split_once('=') {
            let n = name.trim().to_string();
            let v = value.trim().to_string();
            if !n.is_empty() && !v.is_empty() {
                map.insert(n, v);
            }
        }
    }
    map
}

/// 接收用户手动粘贴的 Cookie 值或带字段名的请求头，只保留只读登录需要的会话和设备标识。
/// 不访问浏览器。误粘贴其他来源或限定路径的响应字段、缺少有效登录凭据时返回空值。
pub fn manual_cookie_header(raw: &str) -> Option<String> {
    let raw = raw.trim();
    let value = match raw.split_once(':') {
        Some((name, value)) if name.trim().eq_ignore_ascii_case("cookie") => value,
        _ => raw,
    };
    let mut selected = parse_cookie_header(value);
    for (key, value) in &selected {
        if (key.eq_ignore_ascii_case("domain")
            && !matches!(value.as_str(), "bilibili.com" | ".bilibili.com"))
            || (key.eq_ignore_ascii_case("path") && value != "/")
        {
            return None;
        }
    }
    // 手动粘贴的整行可能还含写操作和刷新凭据，客户端只读访问不需要保存这些字段。
    selected.retain(|key, value| {
        matches!(
            key.as_str(),
            "SESSDATA" | "buvid3" | "buvid4" | "b_nut" | "buvid_fp" | "b_lsid"
        ) && value.bytes().all(|b| b.is_ascii_graphic())
    });
    selected
        .contains_key("SESSDATA")
        .then(|| format_cookie_header(&selected))
}

/// 将Cookie键值映射字典格式化为稳定的HTTP请求头字符串。
pub fn format_cookie_header(cookies: &HashMap<String, String>) -> String {
    let mut keys: Vec<&String> = cookies.keys().collect();
    keys.sort();
    let mut parts = Vec::with_capacity(keys.len());
    for k in keys {
        if let Some(v) = cookies.get(k) {
            parts.push(format!("{k}={v}"));
        }
    }
    parts.join("; ")
}

#[cfg(test)]
mod tests {
    //! 使用沙箱路径验证会话解析、原子覆盖保存、缺失凭据过滤与登出清理。

    use std::collections::HashMap;
    use std::path::PathBuf;
    use std::time::{SystemTime, UNIX_EPOCH};

    use super::{
        format_cookie_header, manual_cookie_header, parse_cookie_header, Session, SessionStore,
    };

    /// 仅接受官网根域下的只读登录信息，保留百分号和等号，过滤其他路径、站点与写操作凭据。
    #[test]
    fn browser_import_requires_scoped_session() {
        let marker = format!("{}%2C==", std::process::id());
        let value = marker.as_str();
        for text in [
            format!("SESSDATA={value}; Domain=bilibili.com.example.org"),
            format!("SESSDATA={value}; domain=passport.bilibili.com"),
            format!("SESSDATA={value}; Path=/login"),
            "SESSDATA=".into(),
            "SESSDATA=;".into(),
            "SESSDATA=\r\n".into(),
            format!("bili_jct={value}; refresh_token={value}; buvid3={value}"),
        ] {
            assert!(manual_cookie_header(&text).is_none());
        }
        let raw =
            format!("SESSDATA={value}; buvid3={value}; bili_jct={value}; refresh_token={value}");
        let header =
            manual_cookie_header(&format!("Cookie: {raw}; Domain=.bilibili.com; Path=/")).unwrap();
        assert!(manual_cookie_header(&raw).as_ref() == Some(&header));
        assert!(manual_cookie_header(&format!("cookie: {raw}")).as_ref() == Some(&header));
        let map = parse_cookie_header(&header);
        assert_eq!(map.len(), 2);
        assert!(map.contains_key("buvid3"));
        assert!(map.get("SESSDATA") == Some(&marker));
    }

    /// 生成位于系统临时目录下的唯一测试会话路径。
    fn sandbox_session_path(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir()
            .join(format!(
                "bilimusic_session_test_{label}_{}_{nanos}",
                std::process::id()
            ))
            .join("session.json")
    }

    /// 含等号与换行的Cookie原文必须无损解析且忽略空值段。
    #[test]
    fn parses_and_formats_cookie_header() {
        let parsed = parse_cookie_header("SESSDATA=abc%2Cdef==;\n bili_jct=xyz; empty=; broken");
        assert_eq!(
            parsed.get("SESSDATA").map(String::as_str),
            Some("abc%2Cdef==")
        );
        assert_eq!(parsed.get("bili_jct").map(String::as_str), Some("xyz"));
        assert!(!parsed.contains_key("empty"));
        assert_eq!(
            format_cookie_header(&parsed),
            "SESSDATA=abc%2Cdef==; bili_jct=xyz"
        );
    }

    /// 保存、重复覆盖保存、加载与登出清理必须在沙箱目录中完整闭环且不遗留.part。
    #[test]
    fn saves_overwrites_loads_and_clears_session() {
        let path = sandbox_session_path("roundtrip");
        let store = SessionStore::with_path(path.clone());

        assert!(store.load().is_none());
        assert!(!store.clear().unwrap());

        let mut cookies = HashMap::new();
        cookies.insert("SESSDATA".into(), "token_v1".into());
        cookies.insert(" ".into(), "ignored".into());
        let s1 = Session {
            cookies,
            uname: "初版用户".into(),
            mid: -5,
            saved_at: 1000.5,
        };
        store.save(&s1).unwrap();

        let loaded1 = store.load().unwrap();
        assert_eq!(loaded1.uname, "初版用户");
        assert_eq!(loaded1.mid, 0);
        assert_eq!(loaded1.cookies.len(), 1);
        assert!(!path.with_file_name("session.json.part").exists());

        // 覆盖保存已有文件（验证Windows与POSIX原子替换均可覆盖）
        let mut cookies2 = HashMap::new();
        cookies2.insert("SESSDATA".into(), "token_v2".into());
        cookies2.insert("bili_jct".into(), "csrf_v2".into());
        let s2 = Session {
            cookies: cookies2,
            uname: "更新用户".into(),
            mid: 42,
            saved_at: 2000.0,
        };
        store.save(&s2).unwrap();

        let loaded2 = store.load().unwrap();
        assert_eq!(loaded2.uname, "更新用户");
        assert_eq!(loaded2.mid, 42);
        assert_eq!(
            loaded2.cookies.get("SESSDATA").map(String::as_str),
            Some("token_v2")
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        assert!(store.clear().unwrap());
        assert!(!path.exists());
        assert!(store.load().is_none());

        if let Some(parent) = path.parent() {
            let _ = std::fs::remove_dir_all(parent);
        }
    }

    /// 缺少SESSDATA的会话文件即使JSON合法也必须按未登录处理。
    #[test]
    fn rejects_session_without_sessdata() {
        let path = sandbox_session_path("no_sessdata");
        let store = SessionStore::with_path(path.clone());
        let mut cookies = HashMap::new();
        cookies.insert("buvid3".into(), "only_buvid".into());
        store
            .save(&Session {
                cookies,
                uname: "匿名".into(),
                mid: 0,
                saved_at: 1.0,
            })
            .unwrap();

        assert!(store.load().is_none());

        if let Some(parent) = path.parent() {
            let _ = std::fs::remove_dir_all(parent);
        }
    }
}
