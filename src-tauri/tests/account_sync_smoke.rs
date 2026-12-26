//! 通过隔离桌面账号和回环接口验证手动登录、公开与私密收藏夹分页和显示设置，不读取用户会话。
#![cfg(target_os = "windows")]

mod support;

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use tauri::{webview::PageLoadEvent, Listener, Manager};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpListener;

use bili_music_lib::api::BiliApi;
use bili_music_lib::cache::AudioCache;
use bili_music_lib::client::{BiliClient, ClientConfig};
use bili_music_lib::db::LibraryDb;
use bili_music_lib::desktop_with_services;
use bili_music_lib::session::SessionStore;

/// 手动粘贴不应触发浏览器启动，记录误调用以便在主测试线程明确报告失败。
static BROWSER_CALLED: AtomicBool = AtomicBool::new(false);

/// 拒绝任何实际启动浏览器的尝试。
fn reject_browser() -> Result<(), String> {
    BROWSER_CALLED.store(true, Ordering::SeqCst);
    Err("手动登录不应启动系统浏览器".into())
}

/// 严格匹配预热、登录、本人收藏夹的只读分页及复查请求，显示设置不得额外访问接口。
async fn serve(listener: TcpListener, client: BiliClient, store: SessionStore) {
    let marker = format!("{}%2C==", std::process::id());
    let nav = "/x/web-interface/nav";
    let login = r#"{"code":0,"data":{"isLogin":true,"mid":37,"uname":"回环账号"}}"#;
    let folders = r#"{"code":0,"data":{"list":[
        {"id":27,"title":"回环收藏夹","media_count":2,"attr":22},
        {"id":28,"title":"公开选曲","media_count":1,"attr":0}
    ]}}"#;
    // 不提供封面或音频地址，打开列表只会访问本机回环接口。
    let page = r#"{"code":0,"data":{"info":{"id":28,"media_count":1},"has_more":false,
        "medias":[{"bvid":"BVlocal","title":"回环曲目"}]}}"#;
    // 私密标记保留在收藏夹上。每页仅提供一条有效曲目，必须按 has_more 请求后续页。
    let private_first = r#"{"code":0,"data":{"info":{"id":27,"media_count":2,"attr":22},"has_more":true,
        "medias":[{"bvid":"BVprivate1","title":"私密首曲"}]}}"#;
    let private_second = r#"{"code":0,"data":{"info":{"id":27,"media_count":2,"attr":22},"has_more":false,
        "medias":[{"bvid":"BVprivate2","title":"私密次曲"}]}}"#;
    let first_path = "/x/v3/fav/resource/list?media_id=27&pn=1&ps=20";
    let public_path = "/x/v3/fav/resource/list?media_id=28&pn=1&ps=20";
    // 更换昵称，防止复查时界面沿用登录时的资料却误判为成功。
    let checked = r#"{"code":0,"data":{"isLogin":true,"mid":37,"uname":"复查通过"}}"#;
    for (path, body, saved) in [
        ("/warmup", "{}", false),
        (nav, login, false),
        (nav, login, true),
        ("/x/v3/fav/folder/created/list-all?up_mid=37", folders, true),
        (public_path, page, true),
        (first_path, private_first, true),
        (
            "/x/v3/fav/resource/list?media_id=27&pn=2&ps=20",
            private_second,
            true,
        ),
        (public_path, page, true),
        (first_path, private_first, true),
        (nav, checked, true),
        (nav, checked, true),
    ] {
        let (mut socket, _) = listener.accept().await.unwrap();
        let mut reader = BufReader::new(&mut socket);
        let mut request = String::new();
        while !request.ends_with("\r\n\r\n") {
            assert_ne!(reader.read_line(&mut request).await.unwrap(), 0);
        }
        assert!(request.starts_with(&format!("GET {path} ")));
        let mut cookies = request
            .lines()
            .filter_map(|line| line.split_once(':'))
            .filter(|(key, _)| key.eq_ignore_ascii_case("cookie"));
        if path != "/warmup" {
            // 只断言匹配结果，失败时也不回显请求头及占位符。
            assert!(cookies
                .next()
                .is_some_and(|(_, value)| value.trim() == format!("SESSDATA={marker}")));
        }
        assert!(cookies.next().is_none());
        assert_eq!(client.has_cookie().await, saved);
        if saved {
            assert!(store.load().is_some_and(
                |session| session.mid == 37 && session.cookies.get("SESSDATA") == Some(&marker)
            ));
        } else {
            assert!(!store.file_path().exists(), "验证通过前不能写入会话");
        }
        let reply = format!(
            "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        socket.write_all(reply.as_bytes()).await.unwrap();
    }
}

/// 在主窗口模拟粘贴、编辑、跨收藏夹翻页和登出，等待每次读写完成后再继续操作。
const DRIVE_MAIN: &str = r#"
    (async () => {
        /** 等待真实控件更新，超时由桌面测试统一处理。 */
        async function until(find) {
            while (!find()) await new Promise(resolve => setTimeout(resolve, 50));
            return find();
        }
        /** 仅操作当前弹窗内已启用的按钮。 */
        const button = text => [...document.querySelectorAll('dialog[open] button:enabled')]
            .find(b => b.textContent.includes(text));
        /** 只把无内容的阶段通知传给测试进程。 */
        const emit = event => window.__TAURI_INTERNALS__.invoke('plugin:event|emit', { event, payload: null });
        /** 读取账号弹窗中的公开状态文字。 */
        const status = () => document.querySelector('dialog[open] [role="status"]')?.innerText ?? '';
        /** 按标题查找侧栏入口，避免将编辑弹窗内的隐藏项算作已展示。 */
        const folder = title => [...document.querySelectorAll('aside button:enabled')]
            .find(item => item.innerText.includes(title));
        /** 同时核对当前夹、曲目数量与顺序，不能仅凭标题切换判定请求成功。 */
        const shows = (name, ...titles) => {
            const rows = document.querySelectorAll('main .track .meta strong');
            return folder(name)?.getAttribute('aria-current') === 'page'
                && rows.length === titles.length
                && titles.every((title, index) => rows[index].innerText.trim() === title);
        };
        /** 仅在第一页确实允许继续加载时点击，末页则验证入口已消失。 */
        const more = () => [...document.querySelectorAll('main button')]
            .find(item => item.innerText.includes('加载更多收藏夹曲目'));
        /** 每次重新打开都检查两个收藏夹的勾选状态，隐藏后仍须保留恢复入口。 */
        async function editFolders(first, second) {
            (await until(() => document.querySelector('aside button[title="编辑收藏夹显示"]:enabled'))).click();
            await until(() => selected(first, second));
        }
        /** 根据标签确定收藏夹身份，不依赖列表顺序。 */
        const checkbox = title => [...document.querySelectorAll('dialog[open] label')]
            .find(label => label.innerText.includes(title))?.querySelector('input[type=checkbox]:enabled');
        /** 同时验证勾选和取消勾选，缺少任一控件均不算通过。 */
        const selected = (first, second) => checkbox('回环收藏夹')?.checked === first
            && checkbox('公开选曲')?.checked === second;
        /** 等待弹窗关闭及侧栏更新，防止下一次打开复用未提交的草稿。 */
        async function finishFolders(action, first, second) {
            (await until(() => button(action))).click();
            await until(() => !document.querySelector('dialog[open]')
                && !!folder('回环收藏夹') === first && !!folder('公开选曲') === second);
        }
        const account = await until(() => document.querySelector('button[title="账号管理"]'));
        account.click();
        await until(() => button('检测账号状态') && status().includes('未登录'));
        const input = await until(() => document.querySelector('dialog[open] input[type=password]:enabled'));
        // 动态生成无效标记，不读取也不修改系统剪贴板。
        input.value = 'SESSDATA=' + __PROCESS_ID__ + '%2C==';
        input.dispatchEvent(new InputEvent('input', { bubbles: true, inputType: 'insertFromPaste' }));
        (await until(() => button('保存并登录'))).click();
        if (input.value) throw new Error('提交后未清空凭据输入框');
        await until(() => !document.querySelector('dialog[open]') && account.innerText.includes('回环账号')
            && document.querySelector('aside')?.innerText.includes('回环收藏夹'));

        await editFolders(true, true);
        button('全不选').click();
        await until(() => selected(false, false));
        await finishFolders('取消', true, true);
        await editFolders(true, true);
        button('全不选').click();
        await until(() => selected(false, false));
        await finishFolders('保存', false, false);
        await editFolders(false, false);
        button('全选').click();
        await until(() => selected(true, true));
        await finishFolders('保存', true, true);

        // 只隐藏当前打开的公开收藏夹，返回发现页，前进和后退均不能再进入隐藏项。
        folder('公开选曲').click();
        await until(() => document.querySelector('main .track')?.innerText.includes('回环曲目')
            && document.querySelector('button[title="后退"]:enabled'));
        await editFolders(true, true);
        checkbox('公开选曲').click();
        await until(() => selected(true, false));
        await finishFolders('保存', true, false);
        await until(() => document.querySelector('aside [aria-current="page"]')?.innerText.includes('音乐发现')
            && !document.querySelector('main')?.innerText.includes('回环曲目')
            && document.querySelector('button[title="后退"]:disabled')
            && document.querySelector('button[title="前进"]:disabled'));

        // 保留私密标记并打开本人收藏夹，旧版在点击入口时会直接拦截，无法读到首曲。
        await editFolders(true, false);
        await until(() => checkbox('回环收藏夹').closest('label').querySelector('[aria-label="私密收藏夹"]'));
        button('全选').click();
        await until(() => selected(true, true));
        await finishFolders('保存', true, true);
        folder('回环收藏夹').click();
        await until(() => shows('回环收藏夹', '私密首曲') && more()?.disabled === false);
        more().click();
        await until(() => shows('回环收藏夹', '私密首曲', '私密次曲') && !more());

        // 从私密夹切换至公开夹再后退，两次都应从目标夹第一页开始，不能合并上一个夹的曲目。
        folder('公开选曲').click();
        await until(() => shows('公开选曲', '回环曲目') && !more());
        (await until(() => document.querySelector('button[title="后退"]:enabled'))).click();
        await until(() => shows('回环收藏夹', '私密首曲') && more()?.disabled === false);
        await editFolders(true, true);
        checkbox('公开选曲').click();
        await until(() => selected(true, false));
        await finishFolders('保存', true, false);
        await until(() => shows('回环收藏夹', '私密首曲')
            && document.querySelector('button[title="前进"]:disabled'));

        account.click();
        await until(() => status().includes('已登录') && status().includes('MID 37') && status().includes('回环账号'));
        (await until(() => button('检测账号状态'))).click();
        await until(() => button('检测账号状态') && status().includes('复查通过') && status().includes('上次检测')
            && status().includes('已登录') && status().includes('MID 37'));
        const verified = new Promise(resolve => window.addEventListener('account-verified', resolve, { once: true }));
        await emit('account-check-ready');
        await verified;
        // 从私密夹退出登录，页面和导航记录必须一并清除，不能后退重看旧账号内容。
        (await until(() => button('退出登录'))).click();
        await until(() => !document.querySelector('dialog[open]') && account.innerText.includes('未登录')
            && document.querySelector('aside')?.innerText.includes('登录查看收藏夹')
            && !document.querySelector('aside').innerText.includes('回环收藏夹')
            && document.querySelector('aside [aria-current="page"]')?.innerText.includes('音乐发现')
            && !document.querySelector('main').innerText.includes('私密首曲')
            && !document.querySelector('main').innerText.includes('私密次曲')
            && document.querySelector('button[title="后退"]:disabled')
            && document.querySelector('button[title="前进"]:disabled'));
        await emit('account-logout-ready');
    })()
"#;

/// 桌面窗口和会话使用测试专属路径，未检测到登录或发生死锁时以超时报告失败。
#[test]
#[ignore = "需要 Windows 图形桌面、WebView2 和已构建的 dist，仅使用本机回环响应"]
fn syncs_isolated_browser_session() {
    support::isolated("syncs_isolated_browser_session", run_webview);
}

/// 通过回环接口和浏览器替身启动桌面应用，登出后独立检查会话已删除且本机显示偏好仍在。
fn run_webview(root: &Path) {
    let listener = tauri::async_runtime::block_on(TcpListener::bind("127.0.0.1:0")).unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let session = root.join("session.json");
    let client = BiliClient::with_store_and_config(
        SessionStore::with_path(session.clone()),
        ClientConfig {
            warmup_url: format!("{base}/warmup"),
            max_retries: 1,
            ..Default::default()
        },
    )
    .unwrap();
    let api = BiliApi::with_base_url(client.clone(), base);
    let server = tauri::async_runtime::spawn(serve(
        listener,
        client.clone(),
        SessionStore::with_path(session.clone()),
    ));
    let db = LibraryDb::open_at(root.join("library.db")).unwrap();
    let cache = AudioCache::with_dir(root.join("Cache")).unwrap();
    let (sent, received) = std::sync::mpsc::channel();
    let mut context = tauri::generate_context!();
    context.config_mut().identifier = "com.bilimusic.login.smoke".into();
    let builder = tauri::Builder::default()
        .any_thread()
        .on_page_load(|webview, page| {
            if webview.label() == "main" && page.event() == PageLoadEvent::Finished {
                webview
                    .eval(DRIVE_MAIN.replace("__PROCESS_ID__", &std::process::id().to_string()))
                    .unwrap();
            }
        });
    let app = desktop_with_services(
        builder,
        client.clone(),
        cache,
        db,
        api.clone(),
        reject_browser,
    )
    .build(context)
    .unwrap();
    let handle = app.handle().clone();
    app.once("account-check-ready", move |_| {
        tauri::async_runtime::spawn(async move {
            let status = api.check_account().await.unwrap();
            assert!(status.has_session && status.user.is_login && status.user.mid == 37);
            server.await.unwrap();
            handle
                .get_webview_window("main")
                .unwrap()
                .eval("window.dispatchEvent(new Event('account-verified'))")
                .unwrap();
        });
    });
    let handle = app.handle().clone();
    app.once("account-logout-ready", move |_| {
        sent.send(()).unwrap();
        handle.exit(0);
    });
    let handle = app.handle().clone();
    let watchdog = tauri::async_runtime::spawn(async move {
        tokio::time::sleep(Duration::from_secs(20)).await;
        handle.exit(2);
    });
    let code = app.run_return(|_, _| {});
    watchdog.abort();
    assert_eq!(code, 0, "未在限定时间内检测到同步成功");
    received.try_recv().expect("窗口意外关闭，登录同步未完成");
    assert!(!session.exists() && !tauri::async_runtime::block_on(client.has_cookie()));
    assert!(!BROWSER_CALLED.load(Ordering::SeqCst));
    let config: serde_json::Value =
        serde_json::from_slice(&std::fs::read(root.join("config.json")).unwrap()).unwrap();
    assert_eq!(
        config["fav_hidden_ids_by_mid"]["37"],
        serde_json::json!([28])
    );
}
