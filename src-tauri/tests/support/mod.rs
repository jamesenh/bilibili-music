//! 账号桌面测试共用的隔离进程，避免 WebView2 退出后仍占用测试数据目录。

use std::{
    fs,
    path::Path,
    process::Command,
    thread,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

/// 仅对子进程设置临时数据目录，并在进程结束后清理本次创建的文件和浏览器缓存。
pub fn isolated(name: &str, exercise: fn(&Path)) {
    if let Some(root) = std::env::var_os("BILIMUSIC_ACCOUNT_SANDBOX") {
        // 看门狗独立于事件循环，即使主线程卡住也能终止测试子进程。
        thread::spawn(|| {
            thread::sleep(Duration::from_secs(45));
            std::process::exit(2);
        });
        return exercise(Path::new(&root));
    }
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let root = std::env::temp_dir().join(format!("bili_account_{}_{stamp}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let status = Command::new(std::env::current_exe().unwrap())
        .env("BILIMUSIC_ACCOUNT_SANDBOX", &root)
        .env("WEBVIEW2_USER_DATA_FOLDER", root.join("WebView2"))
        .args(["--ignored", "--exact", name])
        .status()
        .unwrap();
    // WebView2 的辅助进程可能晚于测试进程释放文件句柄。
    for _ in 0..50 {
        if fs::remove_dir_all(&root).is_ok() {
            break;
        }
        thread::sleep(Duration::from_millis(100));
    }
    assert!(!root.exists(), "未能清理隔离的桌面目录");
    assert!(status.success(), "账号桌面测试未通过");
}
