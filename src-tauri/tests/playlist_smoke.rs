//! 在隔离的 WebView2 中管理并播放自定义歌单，确认同一视频的两个分 P 可独立排序和移除。
#![cfg(target_os = "windows")]

mod support;

use std::{fs, path::Path, sync::mpsc};

use tauri::{webview::PageLoadEvent, Listener};

use bili_music_lib::{
    api::BiliApi,
    cache::AudioCache,
    client::{BiliClient, ClientConfig},
    db::LibraryDb,
    desktop_with_services,
    models::CachedTrackItem,
    session::SessionStore,
};

/// 使用真实界面执行歌单操作，回传失败步骤时只发送固定的测试说明。
const DRIVE_MAIN: &str = r#"
    (async () => {
        let step = '打开歌单窗口';
        /** 等待 Vue 渲染和命令回执，每步最多等待八秒，超时保留当前操作名。 */
        async function until(label, find) {
            step = label;
            for (let i = 0; i < 160; i++) {
                const result = find();
                if (result) return result;
                await new Promise(resolve => setTimeout(resolve, 50));
            }
            throw new Error(label);
        }
        /** 在指定区域内查找已启用且文案匹配的按钮。 */
        const button = (area, text) => [...document.querySelectorAll(area + ' button:enabled')]
            .find(item => item.innerText.includes(text));
        /** 根据当前页面的可见顺序获取曲目行，切页后重新定位。 */
        const rows = () => [...document.querySelectorAll('main .track')];
        /** 通过输入事件触发歌单名称校验，删除确认无需填入名称。 */
        async function submit(label, name) {
            if (name) {
                const input = await until(label + '输入名称', () =>
                    document.querySelector('dialog[open] input[aria-label="歌单名称"]:enabled'));
                input.value = name;
                input.dispatchEvent(new Event('input', { bubbles: true }));
            }
            (await until(label + '提交', () =>
                document.querySelector('dialog[open] button[type="submit"]:enabled'))).click();
            await until(label + '关闭弹窗', () => !document.querySelector('dialog[open]'));
        }
        /** 从缓存页按分 P 标题选曲，不依赖缓存写入顺序。 */
        async function add(part) {
            (await until('选择缓存曲目' + part, () =>
                rows().find(row => row.innerText.includes(part))
                    ?.querySelector('button[title="添加到歌单"]:enabled'))).click();
            (await until('选择目标歌单', () => button('dialog[open]', '测试歌单'))).click();
            await until('添加' + part, () => !document.querySelector('dialog[open]'));
        }
        try {
            (await until('新建歌单', () => document.querySelector('.rail button[title="新建歌单"]:enabled'))).click();
            await submit('新建歌单', '测试歌单');
            await until('打开空歌单', () => document.querySelector('main h1')?.innerText.includes('测试歌单'));
            button('.rail', '本地缓存').click();
            await add('第一首');
            await add('第二首');
            button('.rail', '测试歌单').click();
            await until('确认分 P 的添加顺序和时长', () =>
                document.querySelector('main h1')?.innerText.includes('测试歌单') && rows().length === 2 &&
                rows()[0].innerText.includes('第一首') && rows()[0].innerText.includes('00:05') &&
                rows()[1].innerText.includes('第二首') && rows()[1].innerText.includes('00:06'));
            (await until('上移第二首', () => rows()[1]?.querySelector('button[title="上移"]:enabled'))).click();
            await until('确认调序结果', () => rows()[0]?.innerText.includes('第二首') &&
                rows()[1]?.innerText.includes('第一首'));
            (await until('播放全部', () => button('main', '播放全部'))).click();
            (await until('第二首播放进度达到一秒', () =>
                document.querySelector('.song-name')?.innerText.includes('第二首') &&
                document.querySelector('input[aria-label="播放进度"]')?.valueAsNumber >= 1 &&
                document.querySelector('button[title="暂停"]'))).click();
            (await until('从歌单移除当前曲目', () =>
                rows()[0]?.querySelector('button[title="从歌单移除"]:enabled'))).click();
            await until('仅保留第一首', () => rows().length === 1 && rows()[0].innerText.includes('第一首'));
            (await until('重命名', () => document.querySelector('button[title="重命名歌单"]:enabled'))).click();
            await submit('重命名', '改名成功');
            await until('更新歌单标题和侧栏', () => document.querySelector('main h1')?.innerText.includes('改名成功') &&
                button('.rail', '改名成功') && !button('.rail', '测试歌单'));
            (await until('删除歌单', () => document.querySelector('button[title="删除歌单"]:enabled'))).click();
            await submit('删除歌单');
            await until('从侧栏移除歌单', () => !button('.rail', '改名成功'));
            document.querySelector('button[title="播放队列"]').click();
            await until('歌单编辑不影响当前队列', () => {
                const queue = document.querySelectorAll('.queue-row');
                return queue.length === 2 && queue[0].innerText.includes('第二首') &&
                    queue[1].innerText.includes('第一首');
            });
            step = null;
        } finally {
            await window.__TAURI_INTERNALS__.invoke('plugin:event|emit', { event: 'playlist-finished', payload: step });
        }
    })()
"#;

/// 使用独立进程隔离 WebView2 和数据文件，避免用户的曲库或登录状态影响测试。
#[test]
#[ignore = "需要 Windows 图形桌面、已构建的 dist 和至少 4 秒的本地测试音频"]
fn edits_and_plays_local_playlist() {
    support::isolated("edits_and_plays_local_playlist", exercise);
}

/// 同一测试音频分别写入两个独立的缓存键，使用不同时长检查列表是否保留分 P 元数据。
fn prepare_cache(cache: &AudioCache, db: &LibraryDb) {
    let fixture = std::env::var_os("BILIMUSIC_TEST_M4A").expect("请指定本地生成的测试音频");
    for (cid, page_index, part, duration) in [(101, 1, "第一首", 5), (102, 2, "第二首", 6)] {
        let path = cache.path_for("BVplaylist", cid, 30216, "mp4a.40.2");
        let bytes = fs::copy(&fixture, &path).unwrap();
        db.record_cache_index(&CachedTrackItem {
            file_name: path.file_name().unwrap().to_string_lossy().into_owned(),
            file_path: String::new(),
            bvid: "BVplaylist".into(),
            cid,
            page_index,
            title: "多分 P 合集".into(),
            part: part.into(),
            artist: String::new(),
            cover: String::new(),
            duration,
            quality_id: 30216,
            codec: "mp4a.40.2".into(),
            bandwidth: 64000,
            size_bytes: bytes as i64,
            cached_at: 0,
        })
        .unwrap();
    }
}

/// 预热和业务地址均指向不可用的回环端口，确保播放只依赖本次准备的缓存。
fn exercise(root: &Path) {
    let db = LibraryDb::open_at(root.join("library.db")).unwrap();
    let cache = AudioCache::with_dir(root.join("Cache")).unwrap();
    prepare_cache(&cache, &db);
    let base = "http://127.0.0.1:0";
    let client = BiliClient::with_store_and_config(
        SessionStore::with_path(root.join("session.json")),
        ClientConfig {
            warmup_url: base.into(),
            max_retries: 1,
            ..Default::default()
        },
    )
    .unwrap();
    let api = BiliApi::with_base_url(client.clone(), base);
    let builder = tauri::Builder::default()
        .any_thread()
        .on_page_load(|webview, page| {
            if webview.label() == "main" && page.event() == PageLoadEvent::Finished {
                webview.eval(DRIVE_MAIN).unwrap();
            }
        });
    let mut context = tauri::generate_context!();
    context.config_mut().identifier = "com.bilimusic.playlist.smoke".into();
    context.config_mut().app.windows[0].title = "BiliMusic 自定义歌单测试".into();
    let app = desktop_with_services(builder, client, cache.clone(), db.clone(), api, || {
        Err("测试期间禁止打开系统浏览器".into())
    })
    .build(context)
    .unwrap();
    let handle = app.handle().clone();
    let (sent, received) = mpsc::channel();
    app.once("playlist-finished", move |event| {
        sent.send(event.payload().to_owned()).unwrap();
        handle.exit(0);
    });
    assert_eq!(app.run_return(|_, _| {}), 0);
    let result = received.try_recv().expect("歌单操作完成前窗口意外关闭");
    assert_eq!(result, "null", "歌单桌面测试失败步骤为 {result}");
    assert!(db.list_playlists().unwrap().is_empty(), "删除歌单未生效");
    let history = db.get_play_history().unwrap();
    assert_eq!(history.len(), 1);
    assert_eq!((history[0].cid, history[0].page_index), (102, 2));
    for cid in [101, 102] {
        assert!(
            db.find_cached_track("BVplaylist", cid, Some(30216), cache.get_cache_dir())
                .unwrap()
                .is_some(),
            "删除歌单不应清理分 P 缓存 {cid}"
        );
    }
}
