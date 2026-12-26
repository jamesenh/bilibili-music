//! 在隔离的 Windows 桌面中检查空会话、默认浏览器启动请求和关闭弹窗，不读取用户的浏览器资料。
#![cfg(target_os = "windows")]

mod support;

use std::{
    io::{Read, Write},
    net::TcpListener,
    path::Path,
    sync::atomic::{AtomicUsize, Ordering},
    thread,
};

use bili_music_lib::{
    api::BiliApi,
    cache::AudioCache,
    client::{BiliClient, ClientConfig},
    db::LibraryDb,
    desktop_with_services,
    session::SessionStore,
};
use tauri::{webview::PageLoadEvent, Listener, Manager};

/// 让子进程使用独立的 WebView2 数据目录，退出后再移除本次创建的临时文件。
#[test]
#[ignore = "需 Windows 图形桌面、已构建的 dist，默认浏览器使用隔离替身"]
fn cancels_browser_login_without_session() {
    support::isolated("cancels_browser_login_without_session", exercise);
}

/// 仅给应用启动预热提供一次空响应，空会话检测无需请求 B 站账号接口。
fn loopback_warmup() -> String {
    let server = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}/", server.local_addr().unwrap());
    thread::spawn(move || {
        let (mut stream, _) = server.accept().unwrap();
        let _ = stream.read(&mut [0; 4096]).unwrap();
        stream
            .write_all(b"HTTP/1.1 204 No Content\r\nConnection: close\r\n\r\n")
            .unwrap();
    });
    url
}

/// 记录默认浏览器委托次数，不在自动化测试中打开个人浏览器。
static OPEN_COUNT: AtomicUsize = AtomicUsize::new(0);

/// 第一次由系统接受打开操作，第二次模拟未设置默认浏览器的失败提示。
fn browser_stub() -> Result<(), String> {
    if OPEN_COUNT.fetch_add(1, Ordering::SeqCst) == 0 {
        Ok(())
    } else {
        Err("请检查系统默认浏览器设置".into())
    }
}

/// 操作真实控件，验证启动器的成功与失败都不能直接登录，也不能禁用手动输入。
const DRIVE_MAIN: &str = r#"
    (async () => {
        /** 等待 Vue 完成渲染，超时由桌面子进程统一处理。 */
        async function until(find) {
            while (!find()) await new Promise(resolve => setTimeout(resolve, 100));
            return find();
        }
        /** 按可见文案选择账号弹窗中可操作的按钮。 */
        const button = text => [...document.querySelectorAll('dialog[open] button:enabled')]
            .find(b => b.textContent.includes(text));
        (await until(() => document.querySelector('button[title="账号管理"]'))).click();
        (await until(() => button('检测账号状态'))).click();
        await Promise.resolve();
        await until(() => button('检测账号状态') &&
            document.querySelector('dialog [role="status"]')?.innerText.includes('未登录') &&
            document.querySelector('dialog')?.innerText.includes('上次检测'));
        (await until(() => button('打开 B 站'))).click();
        await until(() => button('打开 B 站') && document.querySelector('dialog').innerText.includes('已请求打开 B 站')
            && document.activeElement === document.querySelector('dialog input[type=password]:enabled')
            && document.querySelector('dialog [role="status"]').innerText.includes('未登录'));
        document.querySelector('dialog [aria-label="关闭账号弹窗"]').click();
        await until(() => !document.querySelector('dialog[open]'));
        document.querySelector('button[title="账号管理"]').click();
        await until(() => button('打开 B 站') && !document.querySelector('dialog [role="alert"]')
            && !document.querySelector('dialog').innerText.includes('已请求打开 B 站'));
        button('打开 B 站').click();
        await until(() => document.querySelector('dialog [role="alert"]')?.innerText.includes('默认浏览器设置')
            && document.querySelector('dialog input[type=password]:enabled') && button('打开 B 站')
            && document.querySelector('dialog [role="status"]').innerText.includes('未登录'));
        await window.__TAURI_INTERNALS__.invoke('plugin:event|emit', {event:'account-smoke-ready', payload:null});
    })()
"#;

/// 使用指定沙箱启动正式命令与页面，验证点击打开网页不会新建应用窗口或保存账号。
fn exercise(root: &Path) {
    let session = root.join("session.json");
    let base = loopback_warmup();
    let client = BiliClient::with_store_and_config(
        SessionStore::with_path(session.clone()),
        ClientConfig {
            warmup_url: base.clone(),
            ..Default::default()
        },
    )
    .unwrap();
    let db = LibraryDb::open_at(root.join("library.db")).unwrap();
    let cache = AudioCache::with_dir(root.join("Cache")).unwrap();
    let builder = tauri::Builder::default()
        .any_thread()
        .on_page_load(|webview, page| {
            assert_eq!(
                webview.label(),
                "main",
                "启动浏览器不应在客户端加载额外页面"
            );
            if page.event() == PageLoadEvent::Finished {
                webview.eval(DRIVE_MAIN).unwrap();
            }
        });
    let mut context = tauri::generate_context!();
    context.config_mut().identifier = "com.bilimusic.account.smoke".into();
    let api = BiliApi::with_base_url(client.clone(), base);
    let app = desktop_with_services(builder, client.clone(), cache, db, api, browser_stub)
        .build(context)
        .unwrap();
    let handle = app.handle().clone();
    let (sent, received) = std::sync::mpsc::channel();
    app.once("account-smoke-ready", move |_| {
        sent.send(handle.webview_windows().len()).unwrap();
        handle.exit(0);
    });
    assert_eq!(app.run_return(|_, _| {}), 0);
    assert_eq!(
        received
            .try_recv()
            .expect("关闭后未恢复登录入口或窗口提前关闭"),
        1
    );
    assert_eq!(OPEN_COUNT.load(Ordering::SeqCst), 2);
    assert!(!tauri::async_runtime::block_on(client.has_cookie()));
    assert!(!session.exists(), "取消登录不得保存会话");
}
