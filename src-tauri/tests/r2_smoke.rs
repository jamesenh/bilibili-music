//! 在隔离 WebView2 和回环桶中验证跨设备曲目信息、封面、手动与开播自动上传及分段播放。

#![cfg(all(target_os = "windows", debug_assertions))]

mod support;

use std::{collections::BTreeMap, fs, path::Path, sync::mpsc};

use tauri::{webview::PageLoadEvent, Listener};
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader},
    net::TcpListener,
    sync::oneshot,
};

use bili_music_lib::{
    api::BiliApi,
    cache::AudioCache,
    client::{BiliClient, ClientConfig},
    db::LibraryDb,
    desktop_with_services,
    models::CachedTrackItem,
    session::SessionStore,
    R2Loopback,
};

/// 使用仓库已有 PNG，浏览器和回环端分别检查解码尺寸和实际字节。
const COVER: &[u8] = include_bytes!("../icons/32x32.png");
/// 静音 WAV 总字节数，含 44 字节的头部，确保未丢失最后一个 IPC 分片。
const WAV_BYTES: usize = 2 * 1024 * 1024 + 44;

/// 只报告固定步骤名，表单中使用的临时占位符和所有请求头都不离开测试进程。
const DRIVE_MAIN: &str = r##"
    (async () => {
        let step = '打开云存储';
        /** 等待 Vue 渲染、网络回执和真实解码，每个步骤最多八秒。 */
        async function until(label, find) {
            step = label;
            for (let i = 0; i < 160; i++) {
                const result = find();
                if (result) return result;
                await new Promise(resolve => setTimeout(resolve, 50));
            }
            throw new Error(label);
        }
        /** 只操作真实页面中已启用的控件。 */
        const enabled = selector => document.querySelector(selector + ':enabled');
        /** 测试凭据每次动态生成，不读取本机账号或环境变量中的凭据。 */
        const marker = size => Array.from(crypto.getRandomValues(new Uint8Array(size)),
            n => n.toString(16).padStart(2, '0')).join('');
        /** 通过真实输入事件更新 Vue 表单。 */
        function fill(selector, value) {
            const input = enabled(selector);
            input.value = value;
            input.dispatchEvent(new Event('input', { bubbles: true }));
            return input;
        }
        /** 上传结束后应重新读取云端对象，按标题确定行，避免假定排列顺序。 */
        const track = title => [...document.querySelectorAll('.r2-track')]
            .find(row => row.querySelector('h3').innerText === title);
        /** 回读上传统计，不以点击成功代替实际网络确认。 */
        const report = () => document.querySelector('.r2-page .progress')?.innerText ?? '';
        /** 滑块的值由音频元素时间事件持续回写。 */
        const progress = () => document.querySelector('input[aria-label="播放进度"]');
        /** 封面须通过应用本地协议读取成功，不能由本机缓存、占位插画或 B 站外链代替。 */
        const cover = img => img?.complete && !img.hidden && img.naturalWidth === 32 &&
            new URL(img.src).hostname === 'cloudcover.localhost';
        /** 分别检查可见的作者、曲目时长和实际加载完成的封面。 */
        function metadata(title, artist, time) {
            const row = track(title);
            return row?.querySelector('.artist')?.innerText === artist &&
                row.querySelector('.duration')?.innerText === time && cover(row.querySelector('img'));
        }
        /** 新目录未授权前保持自动缓存关闭，提交后不允许密码框残留。 */
        async function connect(prefix) {
            await until('输入连接信息', () => enabled('#r2-connect'));
            fill('#r2-account', marker(16));
            fill('#r2-bucket', 'smoke');
            fill('#r2-prefix', prefix);
            const access = fill('#r2-access', marker(16));
            const secret = fill('#r2-secret', marker(32));
            enabled('#r2-connect').click();
            await until('验证连接与凭据清空', () => !access.value && !secret.value &&
                enabled('#r2-auto-cache[aria-checked="false"]') && enabled('#r2-refresh'));
        }
        /** 必须确认播放进度已经推进，排除仅更新了底栏曲名的情况。 */
        async function play(title) {
            (await until('点播' + title, () => track(title)?.querySelector('.play-track:enabled'))).click();
            await until('检查播放进度' + title, () => track(title)?.classList.contains('active') &&
                document.querySelector('.song-name')?.innerText.includes(title) &&
                enabled('button[title="暂停"]') && !progress()?.disabled && progress()?.valueAsNumber >= 0.5);
        }
        try {
            // 本机 B 站缓存的封面只供 Rust 走注入的回环接口，禁止 WebView 在缓存页自行加载外网图片。
            const policy = document.createElement('meta');
            policy.httpEquiv = 'Content-Security-Policy';
            policy.content = "img-src 'self' data: http://cloudcover.localhost https://cloudcover.localhost";
            document.head.append(policy);
            (await until(step, () => enabled('button[title="云存储"]'))).click();
            await connect('music');
            await until('读取另一台设备的作者、时长及封面', () =>
                metadata('已有 & 歌曲', '云端作者', '00:07') && document.querySelectorAll('.r2-track').length === 1);

            (await until('一键上传缓存', () => enabled('#r2-upload-cache'))).click();
            await until('上传后读取分 P 曲名、作者、时长与封面', () =>
                metadata('第二首', '本机作者', '00:05') && report().includes('已上传 1 首'));
            (await until('重复上传缓存', () => enabled('#r2-upload-cache'))).click();
            await until('同名对象跳过', () => report().includes('已上传 0 首') && report().includes('跳过 1 首'));

            // 44 字节的单声道 PCM WAV 头加 2 MiB 静音数据，跨越上传和点播的分片边界。
            const header = new Uint8Array([82,73,70,70,36,0,32,0,87,65,86,69,102,109,116,32,
                16,0,0,0,1,0,1,0,68,172,0,0,136,88,1,0,2,0,16,0,100,97,116,97,0,0,32,0]);
            const picking = new DataTransfer();
            picking.items.add(new File([header, new Uint8Array(2 * 1024 * 1024)], '本地 + 文件.wav', {type:'audio/wav'}));
            const picker = await until('选择本地文件', () => enabled('#r2-files'));
            picker.files = picking.files;
            picker.dispatchEvent(new Event('change', {bubbles: true}));
            await until('分片上传本地文件', () => track('本地 + 文件') && report().includes('已上传 1 首') &&
                document.querySelectorAll('.r2-track').length === 3);

            await play('第二首');
            await until('播放条显示上传的作者与封面', () => cover(document.querySelector('.jacket img')) &&
                document.querySelector('.song-artist')?.innerText.includes('本机作者'));
            enabled('button[title="播放队列"]').click();
            await until('队列显示另一台设备的曲目资料', () => {
                const row = [...document.querySelectorAll('.queue-row')].find(el => el.innerText.includes('已有 & 歌曲'));
                return row?.innerText.includes('云端作者') && row.textContent.includes('00:07') &&
                    cover(row.querySelector('.queue-cover img'));
            });
            enabled('button[title="收起队列"]').click();
            await play('本地 + 文件');
            enabled('button[title="暂停"]').click();
            await until('暂停后定位', () => enabled('button[title="播放"]'));
            // 44.1 kHz、16 位单声道的第 14 秒超出第一段，播放进度必须从新位置继续推进。
            const slider = fill('input[aria-label="播放进度"]', '14');
            slider.dispatchEvent(new Event('change', {bubbles: true}));
            enabled('button[title="播放"]').click();
            await until('跨段定位后恢复播放', () => progress()?.valueAsNumber >= 14.3 && enabled('button[title="暂停"]'));
            await play('已有 & 歌曲');
            await until('播放条显示另一台设备的作者与封面', () => cover(document.querySelector('.jacket img')) &&
                document.querySelector('.song-artist')?.innerText.includes('云端作者'));
            (await until('断开连接', () => enabled('#r2-disconnect'))).click();
            await until('断开后移除播放来源和队列', () => enabled('#r2-connect') &&
                document.querySelector('.song-name')?.innerText.includes('未播放') &&
                document.querySelector('.queue-toggle')?.innerText.trim() === '0' && progress()?.disabled);

            // 换到空目录，避免前一次手动上传的结果使本次自动上传测试误通过。
            await connect('auto');
            await until('确认自动缓存目标为空', () => document.querySelector('.r2-page .empty') && !track('第二首'));
            enabled('#r2-auto-cache').click();
            await until('开启自动缓存', () => enabled('#r2-auto-cache[aria-checked="true"]'));
            enabled('button[title^="已缓存"]').click();
            (await until('本地缓存点播第二首', () => enabled('.track .cover[title="播放 第二首"]'))).click();
            (await until('确认本地曲目已成功开播', () =>
                progress()?.valueAsNumber >= 0.5 && enabled('button[title="暂停"]'))).click();
            enabled('button[title="最近播放"]').click();
            await until('仅本机分 P 进入播放历史', () => document.querySelector('main h1')?.innerText.includes('最近播放') &&
                document.querySelectorAll('main .track').length === 1 &&
                document.querySelector('main .track')?.innerText.includes('第二首'));
            [...document.querySelectorAll('main button')].find(item => item.innerText.includes('清空历史记录')).click();
            await until('清空本次测试的本机播放历史', () => !document.querySelector('main .track'));
            enabled('button[title="云存储"]').click();
            await until('跨页自动上传音频、曲目信息和封面', () => metadata('第二首', '本机作者', '00:05') &&
                document.querySelectorAll('.r2-track').length === 1);
            enabled('#r2-auto-cache').click();
            await until('关闭自动缓存', () => enabled('#r2-auto-cache[aria-checked="false"]'));
            step = null;
        } finally {
            await window.__TAURI_INTERNALS__.invoke('plugin:event|emit', { event: 'r2-finished', payload: step });
        }
    })()
"##;

/// 大小写无关地读取指定头，断言只检查匹配结果，不打印鉴权信息。
fn header<'a>(request: &'a str, name: &str) -> Option<&'a str> {
    request
        .lines()
        .filter_map(|line| line.split_once(':'))
        .find(|(key, _)| key.eq_ignore_ascii_case(name))
        .map(|(_, value)| value.trim())
}

/// 模拟另一台设备留下的歌曲，文件名与曲名刻意不同，且本机曲库完全没有这首歌。
fn remote_objects(fixture: &[u8]) -> BTreeMap<String, Vec<u8>> {
    let key = "music/旧设备 & 01.m4a";
    let info = serde_json::json!({
        "version": 1, "title": "已有 & 歌曲", "artist": "云端作者", "duration": 7,
        "sizeBytes": fixture.len()
    });
    BTreeMap::from([
        (key.to_owned(), fixture.to_vec()),
        (
            format!("{key}.bilimusic.json"),
            serde_json::to_vec(&info).unwrap(),
        ),
        (format!("{key}.bilimusic.cover"), COVER.to_vec()),
    ])
}

/// 检查上传正文和资料契约，确保不会把原始链接、磁盘路径或整部视频时长写入云端。
fn check_upload(key: &str, body: &[u8], fixture: &[u8]) {
    if key == "music/本地 + 文件.wav" {
        assert!(body.starts_with(b"RIFF") && body.len() == WAV_BYTES);
        assert!(body[44..].iter().all(|&sample| sample == 0));
    } else if key == "music/本地 + 文件.wav.bilimusic.json" {
        let info: serde_json::Value = serde_json::from_slice(body).unwrap();
        assert!(
            info["version"] == 1
                && info["sizeBytes"] == WAV_BYTES
                && info["title"] == "本地 + 文件"
        );
        assert!(info.get("source").is_none());
    } else {
        let (_, name) = key.split_once('/').unwrap();
        assert!(name.starts_with("第二首 [bm-"));
        if name.ends_with("].m4a.bilimusic.json") {
            let info: serde_json::Value = serde_json::from_slice(body).unwrap();
            assert!(
                info == serde_json::json!({
                    "version": 1, "title": "第二首", "artist": "本机作者", "duration": 5,
                    "sizeBytes": fixture.len(),
                    "source": {
                        "bvid": "BVr2", "cid": 102, "pageIndex": 2, "title": "测试合集",
                        "qualityId": 30216, "codec": "mp4a.40.2"
                    }
                })
            );
        } else if name.ends_with("].m4a.bilimusic.cover") {
            assert!(body == COVER);
        } else {
            assert!(name.ends_with("].m4a") && body == fixture);
        }
    }
}

/// 依查询参数筛选目录，手动上传和自动缓存使用同一模拟桶的两个独立前缀。
fn list_objects(target: &str, objects: &BTreeMap<String, Vec<u8>>) -> Vec<u8> {
    assert!(target.contains("list-type=2"));
    let query = target.split_once('?').unwrap().1;
    let prefix = query
        .split('&')
        .find_map(|s| s.strip_prefix("prefix="))
        .unwrap();
    assert!(prefix.starts_with("music%2F") || prefix.starts_with("auto%2F"));
    let prefix = urlencoding::decode(prefix).unwrap();
    let mut xml = String::from("<ListBucketResult><IsTruncated>false</IsTruncated>");
    for (key, object) in objects {
        if key.starts_with(prefix.as_ref()) {
            let name = quick_xml::escape::escape(key.as_str());
            xml.push_str(&format!(
                "<Contents><Key>{name}</Key><Size>{}</Size><ETag>\"v1\"</ETag></Contents>",
                object.len()
            ));
        }
    }
    xml.push_str("</ListBucketResult>");
    xml.into_bytes()
}

/// 用实际上传的音频、资料与封面构造分段响应，封面源和存储桶接口须使用独立的请求头。
async fn serve(listener: TcpListener, fixture: Vec<u8>, mut stopped: oneshot::Receiver<()>) {
    let mut objects = remote_objects(&fixture);
    let mut played = std::collections::HashSet::new();
    let mut read_later_block = false;
    let mut duplicates = 0;
    loop {
        let (socket, _) = tokio::select! {
            _ = &mut stopped => break,
            accepted = listener.accept() => accepted.unwrap(),
        };
        let mut reader = BufReader::new(socket);
        let mut request = String::new();
        while !request.ends_with("\r\n\r\n") {
            assert_ne!(reader.read_line(&mut request).await.unwrap(), 0);
            assert!(request.len() < 16 * 1024);
        }
        let mut line = request.split_ascii_whitespace();
        let method = line.next().unwrap();
        let target = line.next().unwrap();
        assert!(header(&request, "cookie").is_none());
        if target == "/cover" {
            assert!(method == "GET" && header(&request, "authorization").is_none());
            let mut socket = reader.into_inner();
            let reply = format!(
                "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Type: image/png\r\nContent-Length: {}\r\n\r\n",
                COVER.len()
            );
            socket.write_all(reply.as_bytes()).await.unwrap();
            socket.write_all(COVER).await.unwrap();
            continue;
        }
        assert!(
            header(&request, "authorization").is_some_and(|v| v.starts_with("AWS4-HMAC-SHA256 "))
        );
        assert!(header(&request, "referer").is_none());
        let (status, headers, bytes) = if target.starts_with("/smoke?") {
            assert!(method == "GET");
            (
                "200 OK",
                "Content-Type: application/xml\r\n".into(),
                list_objects(target, &objects),
            )
        } else {
            let key = urlencoding::decode(target.strip_prefix("/smoke/").unwrap())
                .unwrap()
                .into_owned();
            assert!(key.starts_with("music/") || key.starts_with("auto/"));
            if method == "HEAD" {
                // 同名文件被拒绝后只允许检查长度和版本，不能重写其音频。
                let (status, size) = objects
                    .get(&key)
                    .map_or(("404 Not Found", 0), |object| ("200 OK", object.len()));
                let reply = format!(
                    "HTTP/1.1 {status}\r\nConnection: close\r\nETag: \"v1\"\r\nContent-Length: {size}\r\n\r\n"
                );
                reader
                    .into_inner()
                    .write_all(reply.as_bytes())
                    .await
                    .unwrap();
                continue;
            }
            if method == "PUT" {
                assert!(header(&request, "if-none-match") == Some("*"));
                let len: usize = header(&request, "content-length").unwrap().parse().unwrap();
                assert!(
                    len == fixture.len()
                        || len == WAV_BYTES
                        || len == COVER.len()
                        || len <= 32 * 1024
                );
                let mut body = vec![0; len];
                reader.read_exact(&mut body).await.unwrap();
                check_upload(&key, &body, &fixture);
                let audio = key.ends_with(".m4a") || key.ends_with(".wav");
                if let std::collections::btree_map::Entry::Vacant(entry) = objects.entry(key) {
                    entry.insert(body);
                    ("200 OK", "ETag: \"v1\"\r\n".into(), Vec::new())
                } else {
                    if audio {
                        duplicates += 1;
                    }
                    ("412 Precondition Failed", String::new(), Vec::new())
                }
            } else {
                assert!(method == "GET" && header(&request, "if-match") == Some("\"v1\""));
                let audio = objects.get(&key).expect("只能点播清单中的音频");
                let range = header(&request, "range")
                    .unwrap()
                    .strip_prefix("bytes=")
                    .unwrap();
                let (start, end) = range.split_once('-').unwrap();
                let start: usize = start.parse().unwrap();
                let end: usize = end.parse().unwrap();
                assert!(start <= end && end < audio.len());
                if key.ends_with(".wav") {
                    assert!(end - start < 1024 * 1024, "不能一次性读取整首歌曲");
                    read_later_block |= start >= 1024 * 1024;
                }
                if key.ends_with(".m4a") || key.ends_with(".wav") {
                    played.insert(key);
                }
                let headers = format!(
                    "ETag: \"v1\"\r\nContent-Range: bytes {start}-{end}/{}\r\n",
                    audio.len()
                );
                ("206 Partial Content", headers, audio[start..=end].to_vec())
            }
        };
        let reply = format!(
            "HTTP/1.1 {status}\r\nConnection: close\r\n{headers}Content-Length: {}\r\n\r\n",
            bytes.len()
        );
        let mut socket = reader.into_inner();
        socket.write_all(reply.as_bytes()).await.unwrap();
        socket.write_all(&bytes).await.unwrap();
    }
    assert_eq!(
        objects
            .keys()
            .filter(|key| key.starts_with("music/"))
            .count(),
        8
    );
    assert_eq!(
        objects
            .keys()
            .filter(|key| key.starts_with("auto/"))
            .count(),
        3
    );
    assert_eq!(duplicates, 1);
    assert_eq!(played.len(), 3);
    assert!(read_later_block, "未请求云盘文件的后续分段");
}

/// 给第二个分 P 准备完整缓存，封面地址仅经调试版注入的回环端口读取。
fn prepare_cache(cache: &AudioCache, db: &LibraryDb) -> Vec<u8> {
    let fixture =
        fs::read(std::env::var_os("BILIMUSIC_TEST_M4A").expect("请指定本地测试音频")).unwrap();
    let path = cache.path_for("BVr2", 102, 30216, "mp4a.40.2");
    fs::write(&path, &fixture).unwrap();
    db.record_cache_index(&CachedTrackItem {
        file_name: path.file_name().unwrap().to_string_lossy().into_owned(),
        file_path: String::new(),
        bvid: "BVr2".into(),
        cid: 102,
        page_index: 2,
        title: "测试合集".into(),
        part: "第二首".into(),
        artist: "本机作者".into(),
        cover: "https://i0.hdslb.com/bfs/test.png".into(),
        duration: 5,
        quality_id: 30216,
        codec: "mp4a.40.2".into(),
        bandwidth: 64000,
        size_bytes: fixture.len() as i64,
        cached_at: 0,
    })
    .unwrap();
    fixture
}

/// B 站业务接口指向不可用回环端口，封面与云存储都走测试进程，自动缓存仅写入沙箱偏好。
fn exercise(root: &Path) {
    let db = LibraryDb::open_at(root.join("library.db")).unwrap();
    let cache = AudioCache::with_dir(root.join("Cache")).unwrap();
    let fixture = prepare_cache(&cache, &db);
    let listener = tauri::async_runtime::block_on(TcpListener::bind("127.0.0.1:0")).unwrap();
    let port = listener.local_addr().unwrap().port();
    let (stop, stopped) = oneshot::channel();
    let server = tauri::async_runtime::spawn(serve(listener, fixture, stopped));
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
        .manage(R2Loopback(port))
        .on_page_load(|webview, page| {
            if webview.label() == "main" && page.event() == PageLoadEvent::Finished {
                webview.eval(DRIVE_MAIN).unwrap();
            }
        });
    let mut context = tauri::generate_context!();
    context.config_mut().identifier = "com.bilimusic.r2.smoke".into();
    context.config_mut().app.windows[0].title = "BiliMusic 云存储播放测试".into();
    let app = desktop_with_services(builder, client, cache.clone(), db.clone(), api, || {
        Err("测试期间禁止打开系统浏览器".into())
    })
    .build(context)
    .unwrap();
    let handle = app.handle().clone();
    let (sent, received) = mpsc::channel();
    app.once("r2-finished", move |event| {
        sent.send(event.payload().to_owned()).unwrap();
        handle.exit(0);
    });
    assert_eq!(app.run_return(|_, _| {}), 0);
    let result = received.try_recv().expect("云盘操作完成前窗口意外关闭");
    assert_eq!(result, "null", "云盘桌面测试失败步骤为 {result}");
    stop.send(()).unwrap();
    tauri::async_runtime::block_on(server).unwrap();
    assert!(db.get_play_history().unwrap().is_empty());
    assert_eq!(
        db.get_cached_tracks(cache.get_cache_dir()).unwrap().len(),
        1
    );
    assert!(!root.join("session.json").exists());
    let config: serde_json::Value =
        serde_json::from_slice(&fs::read(root.join("config.json")).unwrap()).unwrap();
    let settings = config["cloud_auto_cache"].as_object().unwrap();
    assert_eq!(settings.len(), 1);
    assert!(settings
        .iter()
        .all(|(key, enabled)| key.len() == 64 && enabled.as_bool() == Some(false)));
}

/// 仅在专用子进程中运行真实前端，不读取本机曲库、账号或 R2 连接。
#[test]
#[ignore = "需要 Windows 图形桌面、已构建的 dist 和至少 4 秒的本地测试音频"]
fn uploads_and_plays_r2() {
    support::isolated("uploads_and_plays_r2", exercise);
}
