//! 本地诊断仅接收固定事件和数值，按天写入独立目录；导出时再次按同一契约过滤。
use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, OpenOptions},
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
    time::{SystemTime, UNIX_EPOCH},
};

/// 只在桌面入口安装日志，独立解析器与测试不会写用户目录。
static LOG: OnceLock<Diagnostics> = OnceLock::new();

/// 固定事件类型防止请求头、签名地址、搜索词或异常正文误入日志。
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub enum Event {
    Startup,
    Search,
    SearchFailed,
    Playback,
    PlaybackFailed,
    CacheHit,
    Downloaded,
    DownloadQueued,
    DownloadCompleted,
    DownloadFailed,
    Login,
    Logout,
    PreferencesFailed,
    ApiStatus,
    MediaStatus,
    NetworkFailed,
    Retry,
    DecodeFailed,
}

/// 级别从配置读取，日志事件不可自行绕过过滤。
#[derive(Debug, Clone, Copy, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "UPPERCASE")]
enum Level {
    Debug,
    Info,
    Warning,
    Error,
    Critical,
}

/// 记录时间和受限的数字参数（HTTP状态码、音质或分P计数）。
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    unix_ms: u64,
    level: Level,
    event: Event,
    value: i32,
}

/// 使用独立目录和串行文件操作，防止轮转时被读取到半行。
struct Diagnostics {
    dir: PathBuf,
    level: Level,
    last_day: Mutex<String>,
}

/// 当前Unix毫秒，系统时钟回拨至纪元前时回退为零。
fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// 复用已有SQLite的本地日历转换，避免新增日期依赖。时钟超出范围返回错误。
fn day(ms: u64) -> Result<String> {
    let clock = rusqlite::Connection::open_in_memory()?;
    Ok(clock.query_row(
        "SELECT date(?1,'unixepoch','localtime')",
        [ms / 1000],
        |row| row.get(0),
    )?)
}

/// 日志和导出包均限制为当前用户可读写，避免意外继承宽松的POSIX权限。
fn private_file() -> OpenOptions {
    let mut options = OpenOptions::new();
    options.write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
}

/// 只认本客户端日期文件名，不遍历其他目录和符号链接，读取失败返回错误。
fn files(dir: &Path) -> Result<Vec<PathBuf>> {
    let mut paths = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        if !entry.file_type()?.is_file() {
            continue;
        }
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if let Some(date) = name
            .strip_prefix("desktop-")
            .and_then(|v| v.strip_suffix(".log"))
        {
            if date.len() == 10
                && date.bytes().enumerate().all(|(i, b)| {
                    if i == 4 || i == 7 {
                        b == b'-'
                    } else {
                        b.is_ascii_digit()
                    }
                })
            {
                paths.push(entry.path());
            }
        }
    }
    paths.sort();
    Ok(paths)
}

impl Diagnostics {
    /// 按配置过滤等级，故障不会阻止应用正常运行。
    fn new(dir: PathBuf, level: &str) -> Self {
        let level = match level {
            "DEBUG" => Level::Debug,
            "WARNING" => Level::Warning,
            "ERROR" => Level::Error,
            "CRITICAL" => Level::Critical,
            _ => Level::Info,
        };
        Self {
            dir,
            level,
            last_day: Mutex::new(String::new()),
        }
    }

    /// 每个本地日单独一份，保留当天和前七份；磁盘不可用时返回错误。
    fn append(&self, ms: u64, event: Event, value: i32) -> Result<()> {
        let level = match event {
            Event::ApiStatus | Event::MediaStatus if value < 400 => Level::Debug,
            Event::Retry => Level::Warning,
            Event::ApiStatus
            | Event::MediaStatus
            | Event::NetworkFailed
            | Event::PlaybackFailed
            | Event::SearchFailed
            | Event::DownloadFailed
            | Event::PreferencesFailed
            | Event::DecodeFailed => Level::Error,
            _ => Level::Info,
        };
        if level < self.level {
            return Ok(());
        }
        let mut previous = self.last_day.lock().map_err(|_| anyhow!("日志锁不可用"))?;
        let today = day(ms)?;
        fs::create_dir_all(&self.dir)?;
        let path = self.dir.join(format!("desktop-{today}.log"));
        anyhow::ensure!(!path.is_symlink(), "日志路径不能为符号链接");
        let mut output = private_file().append(true).create(true).open(path)?;
        serde_json::to_writer(
            &mut output,
            &Record {
                unix_ms: ms,
                level,
                event,
                value,
            },
        )?;
        writeln!(output)?;
        if *previous != today {
            let paths = files(&self.dir)?;
            for old in paths.iter().take(paths.len().saturating_sub(8)) {
                fs::remove_file(old)?;
            }
            *previous = today;
        }
        Ok(())
    }

    /// 仅读取合法的结构化记录，再序列化到独立的ZIP中；不打包整个目录。
    fn export(&self, dest: &Path) -> Result<PathBuf> {
        let mut data = Vec::new();
        {
            let _guard = self.last_day.lock().map_err(|_| anyhow!("日志锁不可用"))?;
            for path in files(&self.dir)?.into_iter().rev().take(8) {
                for line in BufReader::new(fs::File::open(path)?).split(b'\n') {
                    if let Ok(record) = serde_json::from_slice::<Record>(&line?) {
                        serde_json::to_writer(&mut data, &record)?;
                        data.push(b'\n');
                    }
                }
            }
        }
        anyhow::ensure!(!data.is_empty(), "当前没有可导出的诊断记录");
        let ms = now();
        let path = dest.join(format!("BiliMusic-logs-{}-{ms}.zip", day(ms)?));
        let mut file = private_file().create_new(true).open(&path)?;
        if let Err(e) = archive(&mut file, &data).and_then(|_| file.sync_all()) {
            drop(file);
            let _ = fs::remove_file(&path);
            return Err(e.into());
        }
        Ok(path)
    }
}

/// 生成单文件的标准ZIP存储包（不压缩），只处理固定文件名和已脱敏字节，不接受外部路径。
fn archive(out: &mut impl Write, data: &[u8]) -> std::io::Result<()> {
    let size = u32::try_from(data.len()).map_err(|_| std::io::Error::other("导出内容过大"))?;
    let name = b"bilimusic.log";
    // ZIP存储条目要求CRC-32；使用反射多项式，避免为导出增加依赖。
    let mut crc = u32::MAX;
    for &byte in data {
        crc ^= byte as u32;
        for _ in 0..8 {
            crc = (crc >> 1) ^ if crc & 1 == 1 { 0xedb88320 } else { 0 };
        }
    }
    let mut fields = Vec::new();
    // 版本、标志、存储方式、时间、DOS最早日期。
    for v in [20u16, 0, 0, 0, 33] {
        fields.extend(v.to_le_bytes());
    }
    for v in [!crc, size, size] {
        fields.extend(v.to_le_bytes());
    }
    fields.extend((name.len() as u16).to_le_bytes());
    fields.extend([0, 0]);
    out.write_all(b"PK\x03\x04")?;
    out.write_all(&fields)?;
    out.write_all(name)?;
    out.write_all(data)?;
    let offset = 30 + name.len() as u32 + size;
    // 中央目录和目录结束记录只有一个条目，偏移从归档起点计数。
    out.write_all(b"PK\x01\x02\x14\x00")?;
    out.write_all(&fields)?;
    // 注释长度、磁盘号、内部属性各2字节，外部属性与本地头偏移各4字节。
    out.write_all(&[0; 14])?;
    out.write_all(name)?;
    out.write_all(b"PK\x05\x06\x00\x00\x00\x00\x01\x00\x01\x00")?;
    out.write_all(&(46 + name.len() as u32).to_le_bytes())?;
    out.write_all(&offset.to_le_bytes())?;
    out.write_all(&[0, 0])
}

/// 从平台提供的用户目录拼出日志写入和文件管理器共用的路径。
fn desktop_log_dir(root: &Path) -> PathBuf {
    // Windows 文件写入接受混合分隔符，但 explorer.exe 可能因此打开“文档”，需逐段拼接。
    #[cfg(target_os = "windows")]
    let base = root.join("BiliMusic").join("Logs");
    #[cfg(target_os = "macos")]
    let base = root.join("Library/Logs/BiliMusic");
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let base = root.join("BiliMusic");
    base.join("Rust")
}

/// 桌面入口按平台选择独立的诊断目录，无法定位时关闭日志，不回退到会话目录。
pub fn init(level: &str) {
    #[cfg(target_os = "windows")]
    let root = dirs::data_local_dir();
    #[cfg(target_os = "macos")]
    let root = dirs::home_dir();
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    let root = dirs::state_dir();
    if let Some(root) = root {
        let _ = LOG.set(Diagnostics::new(desktop_log_dir(&root), level));
        record(Event::Startup, 0);
    }
}

/// 日志写入失败不影响下载和播放，所有调用点都只能提交枚举与整数。
pub fn record(event: Event, value: i32) {
    if let Some(log) = LOG.get() {
        let _ = log.append(now(), event, value);
    }
}

/// 返回当前日志目录，目录不可用时返回错误。
pub fn directory() -> Result<PathBuf> {
    let log = LOG.get().ok_or_else(|| anyhow!("日志目录不可用"))?;
    fs::create_dir_all(&log.dir)?;
    Ok(log.dir.clone())
}

/// 导出到系统下载目录；不可用时改存日志目录，失败时不保留半个压缩包。
pub fn export() -> Result<PathBuf> {
    let log = LOG.get().ok_or_else(|| anyhow!("日志目录不可用"))?;
    let dir = dirs::download_dir()
        .filter(|p| p.is_dir())
        .unwrap_or_else(|| log.dir.clone());
    log.export(&dir)
}

#[cfg(test)]
mod tests {
    //! 只使用独立路径验证目录拼接、轮转、级别与导出内容白名单。
    use super::*;

    /// 资源管理器接收原始路径，直接比较 Path 会忽略 Windows 上两种分隔符的区别。
    #[cfg(target_os = "windows")]
    #[test]
    fn windows_log_dir_uses_native_separators_for_explorer() {
        let dir = desktop_log_dir(Path::new(r"C:\测试 用户\AppData\Local"));
        assert_eq!(
            dir.as_os_str(),
            r"C:\测试 用户\AppData\Local\BiliMusic\Logs\Rust"
        );
    }

    /// 即使其他文件或外部追加的文本含敏感内容，导出也只保留已知结构的事件。
    #[test]
    fn rotates_and_exports_only_valid_records() {
        let root = std::env::temp_dir().join(format!("bili_log_{}_{}", std::process::id(), now()));
        let log = Diagnostics::new(root.clone(), "INFO");
        log.append(now(), Event::ApiStatus, 200).unwrap();
        assert!(!root.exists());
        for n in 0..10 {
            log.append(1700000000000 + n * 86400000, Event::Playback, 30216)
                .unwrap();
        }
        let list = files(&root).unwrap();
        assert_eq!(list.len(), 8);
        fs::write(root.join("session.json"), b"private-fixture").unwrap();
        private_file()
            .append(true)
            .open(&list[0])
            .unwrap()
            .write_all(b"private-fixture\n")
            .unwrap();
        let data = fs::read(log.export(&root).unwrap()).unwrap();
        assert!(data.starts_with(b"PK\x03\x04"));
        assert_eq!(
            String::from_utf8_lossy(&data).matches("Playback").count(),
            8
        );
        assert!(!String::from_utf8_lossy(&data).contains("private-fixture"));
        let mut reference = Vec::new();
        archive(&mut reference, b"123456789").unwrap();
        let end = reference.len() - 22;
        let offset = u32::from_le_bytes(reference[end + 16..end + 20].try_into().unwrap()) as usize;
        let length = u32::from_le_bytes(reference[end + 12..end + 16].try_into().unwrap()) as usize;
        assert_eq!(offset + length, end);
        assert_eq!(&reference[offset + 46..end], b"bilimusic.log");
        assert_eq!(&reference[14..18], &0xcbf43926u32.to_le_bytes());
        fs::remove_dir_all(root).unwrap();
    }
}
