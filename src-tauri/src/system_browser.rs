//! 将固定的 B 站首页交给系统默认浏览器，用户的浏览器自行选择配置和登录会话。

/// 仅打开官网，不接受前端地址、命令参数或账号信息。
const BILIBILI_HOME: &str = "https://www.bilibili.com/";

/// 某些桌面启动器会等待浏览器退出，只限制客户端等待回执的时间，不干预用户浏览器。
pub(crate) async fn request_open(
    launch: impl FnOnce() -> Result<(), String> + Send + 'static,
) -> Result<(), String> {
    let task = tokio::task::spawn_blocking(launch);
    tokio::time::timeout(std::time::Duration::from_secs(8), task)
        .await
        .map_err(|_| "暂未收到系统回执，请检查浏览器或手动打开 B 站")?
        .map_err(|_| "无法启动默认浏览器，请手动打开 B 站")?
}

/// 请求默认浏览器打开 B 站，系统接受请求后仍需由客户端单独验证账号状态。
/// 系统启动可能阻塞，命令层应在阻塞线程池调用。
///
/// # Errors
/// 系统无法启动浏览器时返回安全的中文提示。
pub fn open_bilibili() -> Result<(), String> {
    open_with(launch_browser)
}

/// 通过可注入的系统启动器核实唯一参数，测试时无需实际打开浏览器。
fn open_with(launch: impl FnOnce(&str) -> bool) -> Result<(), String> {
    if launch(BILIBILI_HOME) {
        Ok(())
    } else {
        Err("无法打开 B 站，请检查系统默认浏览器设置".into())
    }
}

/// 直接调用 Windows 的 HTTPS 协议关联，避免启动命令解释器或弹出控制台。
#[cfg(windows)]
fn launch_browser(url: &str) -> bool {
    use std::ffi::c_void;
    use std::ptr::{null, null_mut};

    #[link(name = "ole32")]
    unsafe extern "system" {
        /// 为可能使用 COM 的系统协议处理器初始化当前线程。
        #[link_name = "CoInitializeEx"]
        fn co_initialize_ex(reserved: *mut c_void, flags: u32) -> i32;
        /// 配对释放本次初始化增加的线程引用。
        #[link_name = "CoUninitialize"]
        fn co_uninitialize();
    }

    #[link(name = "shell32")]
    unsafe extern "system" {
        /// 使用系统注册的默认操作打开目标，返回值按 Windows 约定作为整数判断。
        #[link_name = "ShellExecuteW"]
        fn shell_execute(
            owner: *mut c_void,
            operation: *const u16,
            target: *const u16,
            parameters: *const u16,
            directory: *const u16,
            show: i32,
        ) -> *mut c_void;
    }

    /// Shell 扩展可能依赖单线程单元，按系统建议同时禁用旧式 OLE 1.0 DDE。
    const COM_FLAGS: u32 = 0x2 | 0x4;
    /// 允许系统按正常方式显示浏览器窗口。
    const SW_SHOWNORMAL: i32 = 1;
    let target: Vec<u16> = url.encode_utf16().chain([0]).collect();
    // 安全性：固定地址的 UTF-16 缓冲区在调用期间有效且以零结尾，可选参数均为空指针。
    // COM 即使返回已初始化的 S_FALSE，也必须在当前线程配对释放一次。
    unsafe {
        if co_initialize_ex(null_mut(), COM_FLAGS) < 0 {
            return false;
        }
        let result = shell_execute(
            null_mut(),
            null(),
            target.as_ptr(),
            null(),
            null(),
            SW_SHOWNORMAL,
        );
        co_uninitialize();
        result as isize > 32
    }
}

/// 使用桌面系统的关联程序，地址作为单个参数传入，启动器输出不进入应用日志。
#[cfg(not(windows))]
fn launch_browser(url: &str) -> bool {
    use std::process::{Command, Stdio};

    let program = if cfg!(target_os = "macos") {
        "/usr/bin/open"
    } else {
        "xdg-open"
    };
    Command::new(program)
        .arg(url)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|status| status.success())
}

#[cfg(test)]
mod tests {
    //! 默认使用启动器替身，真实系统浏览器仅由显式选中的桌面冒烟调用。

    use super::{open_with, request_open};

    /// 单独验证系统接受打开官网请求，不读取页面、浏览器进程或用户登录状态。
    #[tokio::test]
    #[ignore = "将用系统默认浏览器打开 B 站首页，需图形桌面和已配置的 HTTPS 关联"]
    async fn opens_real_default_browser() {
        request_open(super::open_bilibili).await.unwrap();
    }

    /// 启动入口只能交付固定的 HTTPS 官网地址，站外、伪装域名和本地地址均不能成为启动目标。
    #[test]
    fn limits_browser_navigation() {
        open_with(|url| {
            let parsed = reqwest::Url::parse(url).unwrap();
            assert_eq!(parsed.scheme(), "https");
            assert_eq!(parsed.host_str(), Some("www.bilibili.com"));
            assert_eq!(parsed.path(), "/");
            for other in [
                "https://passport.bilibili.com/login",
                "https://passport.bilibili.com.example.org/",
                "https://www.bilibili.com:444/",
                "https://example.org@passport.bilibili.com/",
                "http://www.bilibili.com/",
                "https://tauri.localhost/",
                "file:///index.html",
            ] {
                assert_ne!(url, other);
            }
            true
        })
        .unwrap();
    }

    /// 丢弃旧弹窗的等待后，新弹窗仍可发起独立请求，旧系统回执不再影响新请求。
    #[tokio::test]
    async fn cancel_only_current_login() {
        let (release, wait) = std::sync::mpsc::channel();
        let mut old = Box::pin(request_open(move || {
            wait.recv().unwrap();
            Err("旧请求已失效".into())
        }));
        assert!(futures_util::poll!(&mut old).is_pending());
        drop(old);
        assert!(request_open(|| Ok(())).await.is_ok());
        release.send(()).unwrap();
        assert_eq!(
            request_open(|| Err("无法打开".into())).await.unwrap_err(),
            "无法打开"
        );
    }

    /// 系统启动器只能收到公开的固定首页，不能附带浏览器配置或凭据。
    #[test]
    fn opens_only_bilibili_home() {
        open_with(|url| {
            assert_eq!(url, "https://www.bilibili.com/");
            true
        })
        .unwrap();
    }

    /// 系统拒绝启动请求时向界面报告失败，避免误认为浏览器已打开。
    #[test]
    fn reports_launch_failure() {
        assert_eq!(
            open_with(|_| false).unwrap_err(),
            "无法打开 B 站，请检查系统默认浏览器设置"
        );
    }
}
