//! 串行调度合集下载，控制命令与进度写入由同一任务处理，暂停后不会有迟到的写入。
use crate::diagnostics::{record, Event};
use crate::{
    api::BiliApi,
    db::LibraryDb,
    models::{DownloadTask, TaskAction, Video},
    resolver::AudioResolver,
};
use anyhow::{anyhow, Result};
use std::collections::HashMap;
use tokio::sync::{mpsc, oneshot};

/// 后台任务与播放共享解析器和单飞锁，各自独立取消。
#[derive(Clone)]
pub struct Downloads(mpsc::Sender<Request>);

/// 等待入库结果的操作，视频只作展示，恢复时始终按完整详情核对。
enum Operation {
    Add(Video, Option<i32>),
    Control(TaskAction, Option<String>),
}

/// 命令在入库后应答，不阻塞界面等待整个合集。
type Request = (Operation, oneshot::Sender<Result<()>>);

/// 单个消费者按入队时间依次处理任务，恢复时新选的音质仅影响缺失分P。
pub struct Worker {
    db: LibraryDb,
    api: BiliApi,
    resolver: AudioResolver,
    rx: mpsc::Receiver<Request>,
    qualities: HashMap<String, i32>,
    /// 旧版任务表不记录音质，重启后按上次的播放偏好恢复。
    default_quality: i32,
}

impl Downloads {
    /// 创建独立调度器，启动时将上次未完成的任务暂停；数据库不可用时返回错误。
    pub fn new(db: LibraryDb, api: BiliApi, resolver: AudioResolver) -> Result<(Self, Worker)> {
        db.reset_downloads()?;
        let (tx, rx) = mpsc::channel(32);
        Ok((
            Self(tx),
            Worker {
                default_quality: crate::config::Config::new(
                    db.path().with_file_name("config.json"),
                )
                .load()
                .quality,
                db,
                api,
                resolver,
                rx,
                qualities: HashMap::new(),
            },
        ))
    }

    /// 提交任务并确认入库，调度器已退出或操作失败时返回错误。
    async fn request(&self, op: Operation) -> Result<()> {
        let (tx, rx) = oneshot::channel();
        self.0
            .send((op, tx))
            .await
            .map_err(|_| anyhow!("下载服务已停止"))?;
        rx.await.map_err(|_| anyhow!("下载服务未响应"))?
    }

    /// 追加或恢复指定合集，入队失败返回错误。
    pub async fn add(&self, video: Video, quality: Option<i32>) -> Result<()> {
        self.request(Operation::Add(video, quality)).await
    }

    /// 调整单条或全部任务的状态，操作失败返回错误。
    pub async fn control(&self, action: TaskAction, bvid: Option<String>) -> Result<()> {
        self.request(Operation::Control(action, bvid)).await
    }
}

impl Worker {
    /// 串行消费命令，正在下载时也优先接收暂停和移除请求。
    pub async fn run(mut self) {
        loop {
            let next = self
                .db
                .downloads()
                .ok()
                .and_then(|tasks| tasks.into_iter().find(|t| t.state == "pending"));
            let Some(mut task) = next else {
                let Some(req) = self.rx.recv().await else {
                    return;
                };
                self.handle(req, None);
                continue;
            };
            let bvid = task.bvid.clone();
            let quality = Some(
                self.qualities
                    .get(&bvid)
                    .copied()
                    .unwrap_or(self.default_quality),
            );
            let db = self.db.clone();
            let api = self.api.clone();
            let resolver = self.resolver.clone();
            let result = {
                let work = download(&db, &api, &resolver, &mut task, quality);
                tokio::pin!(work);
                loop {
                    tokio::select! {
                        biased;
                        msg=self.rx.recv()=> {
                            let Some(req)=msg else {return};
                            // 离开作用域会丢弃下载Future，临时文件守卫随即清理未完成的分P。
                            if self.handle(req,Some(&bvid)) {break None}
                        }
                        result=&mut work=>break Some(result),
                    }
                }
            };
            if let Some(result) = result {
                if result.is_ok() {
                    record(Event::DownloadCompleted, task.done_pages as i32);
                    task.state = "done".into();
                    task.page_index = 0;
                    self.qualities.remove(&bvid);
                } else {
                    record(Event::DownloadFailed, task.page_index as i32);
                    task.state = "failed".into();
                    // 禁止把上游异常里的签名URL或凭据写进可长期保留的任务表。
                    task.error =
                        "缓存失败，请检查网络、可用空间或稍后重试。其余任务已暂停。".into();
                }
                if db.save_progress(&task).is_err() {
                    return;
                }
            }
        }
    }

    /// 只有成功暂停或移除当前任务才中断其Future，其他控制命令不会影响正在写入的分P。
    fn handle(&mut self, (op, tx): Request, current: Option<&str>) -> bool {
        let mut cancel = false;
        let result = match op {
            Operation::Add(video, quality) => {
                let result = self.db.enqueue(&video);
                if result.is_ok() {
                    if let Some(q) = quality {
                        self.qualities.insert(video.bvid, q);
                    }
                }
                result
            }
            Operation::Control(action, id) => {
                let result = self.db.control_download(&action, id.as_deref());
                if result.is_ok() {
                    cancel = matches!(action, TaskAction::PauseAll)
                        || (matches!(action, TaskAction::Pause | TaskAction::Remove)
                            && id.as_deref() == current);
                    if let (TaskAction::Remove, Some(id)) = (action, id) {
                        self.qualities.remove(&id);
                    }
                }
                result
            }
        };
        let _ = tx.send(result);
        cancel
    }
}

/// 重建进度时仅跳过至少有一档有效缓存的分 P，损坏的分 P 重新下载。接口、写盘或记账失败时中止整批。
async fn download(
    db: &LibraryDb,
    api: &BiliApi,
    resolver: &AudioResolver,
    task: &mut DownloadTask,
    quality: Option<i32>,
) -> Result<()> {
    task.state = "running".into();
    task.page_index = 0;
    db.save_progress(task)?;
    let video = api.get_video_detail(&task.bvid).await?;
    anyhow::ensure!(!video.pages.is_empty(), "没有可下载的分P");
    task.total_pages = video.pages.len();
    task.done_pages = 0;
    task.bytes_done = 0;
    let mut missing = Vec::new();
    for (i, page) in video.pages.iter().enumerate() {
        if let Some(hit) = resolver.local_audio(&video, page, None).await {
            task.done_pages += 1;
            task.bytes_done += std::fs::metadata(hit.local_path)?.len();
        } else {
            missing.push(i)
        }
    }
    for index in missing {
        task.page_index = index + 1;
        db.save_progress(task)?;
        let hit = resolver
            .cache_page_background(video.clone(), index, quality)
            .await?;
        task.bytes_done += std::fs::metadata(hit.local_path)?.len();
        task.done_pages += 1;
        db.save_progress(task)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    //! 仅使用回环服务与可注入的独立目录，验证暂停、恢复、失败隔离与磁盘对账。
    use super::*;
    use crate::{
        cache::{audio_response, audio_sample, AudioCache},
        client::{BiliClient, ClientConfig},
        session::SessionStore,
    };
    use std::fs;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
        time::{timeout, Duration},
    };

    /// 构造搜索态的任务，要求调度器通过接口补齐分P。
    fn sample(id: &str) -> Video {
        Video {
            bvid: id.into(),
            title: id.into(),
            aid: 0,
            pic: String::new(),
            owner_name: String::new(),
            owner_mid: 0,
            duration: 0,
            pages: vec![],
        }
    }

    /// 只等预期状态，超时则失败，避免错误被后台挂起掩盖。
    async fn wait_for(db: &LibraryDb, state: &str) {
        timeout(Duration::from_secs(5), async {
            loop {
                if db
                    .downloads()
                    .unwrap()
                    .first()
                    .is_some_and(|t| t.state == state)
                {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
    }

    /// 一条失败应原子暂停后续任务，重复入队不重复建行，重开库后必须手动继续。
    #[test]
    fn restart_pause_failure_and_bulk_actions() {
        let root = std::env::temp_dir().join(format!("bili_tasks_sql_{}", std::process::id()));
        let path = root.join("library.db");
        let db = LibraryDb::open_at(path.clone()).unwrap();
        for id in ["A", "B", "A"] {
            db.enqueue(&sample(id)).unwrap();
        }
        let mut tasks = db.downloads().unwrap();
        assert_eq!(tasks.len(), 2);
        tasks[0].state = "failed".into();
        tasks[0].done_pages = 3;
        db.save_progress(&tasks[0]).unwrap();
        assert_eq!(db.downloads().unwrap()[1].state, "paused");
        db.control_download(&TaskAction::ResumeAll, None).unwrap();
        assert!(db.downloads().unwrap().iter().all(|t| t.state == "pending"));
        drop(db);
        let db = LibraryDb::open_at(path).unwrap();
        db.reset_downloads().unwrap();
        assert!(db.downloads().unwrap().iter().all(|t| t.state == "paused"));
        assert_eq!(db.downloads().unwrap()[0].done_pages, 3);
        db.control_download(&TaskAction::Remove, Some("B")).unwrap();
        assert_eq!(db.downloads().unwrap().len(), 1);
        drop(db);
        fs::remove_dir_all(root).unwrap();
    }

    /// 仅跳过有效的第一 P，第二 P 的错误页须重下。暂停丢弃临时文件，继续后移除记录不删音频。
    #[tokio::test]
    async fn pause_in_flight_resume_only_missing_pages() {
        let root = std::env::temp_dir().join(format!("bili_tasks_http_{}", std::process::id()));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let client = BiliClient::with_store_and_config(
            SessionStore::with_path(root.join("session.json")),
            ClientConfig {
                warmup_url: format!("{base}/warmup"),
                min_request_interval: Duration::ZERO,
                max_retries: 1,
                ..Default::default()
            },
        )
        .unwrap();
        let api = BiliApi::with_base_url(client.clone(), base.clone());
        let cache = AudioCache::with_dir(root.join("cache")).unwrap();
        let db = LibraryDb::open_at(root.join("library.db")).unwrap();
        let first = cache.path_for("BVdemo", 101, 30216, "mp4a.40.2");
        let second = cache.path_for("BVdemo", 102, 30280, "mp4a.40.2");
        fs::write(&first, audio_sample(b"first")).unwrap();
        fs::write(&second, b"<html>302 Found</html>").unwrap();
        let resolver = AudioResolver::new(client, api.clone(), cache.clone(), db.clone());
        let (queue, worker) = Downloads::new(db.clone(), api, resolver).unwrap();
        let runner = tokio::spawn(worker.run());
        let server = tokio::spawn(async move {
            let mut streams = 0;
            let mut held = None;
            loop {
                let (mut socket, _) = listener.accept().await.unwrap();
                let mut buf = [0; 2048];
                let n = socket.read(&mut buf).await.unwrap();
                let request = String::from_utf8_lossy(&buf[..n]);
                let line = request.lines().next().unwrap();
                let body = if line.contains("/warmup") {
                    "ok".to_owned()
                } else if line.contains("/view?") {
                    serde_json::json!({"code":0,"data":{"bvid":"BVdemo","title":"测试合集","pages":[
                        {"page":1,"cid":101,"duration":20},{"page":2,"cid":102,"duration":40}]}})
                    .to_string()
                } else if line.contains("/playurl?") {
                    assert!(line.contains("cid=102"));
                    serde_json::json!({"code":0,"data":{"dash":{"audio":[{"id":30280,"codecs":"mp4a.40.2","baseUrl":format!("{base}/media")}]}}}).to_string()
                } else {
                    assert!(line.contains("/media"));
                    streams += 1;
                    if streams == 1 {
                        socket
                            .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\npart")
                            .await
                            .unwrap();
                        held = Some(socket);
                        continue;
                    }
                    socket.write_all(&audio_response(b"second")).await.unwrap();
                    drop(held);
                    break;
                };
                let response = format!(
                    "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{}",
                    body.len(),
                    body
                );
                socket.write_all(response.as_bytes()).await.unwrap();
            }
        });
        queue.add(sample("BVdemo"), Some(30280)).await.unwrap();
        let has_part = || {
            fs::read_dir(cache.get_cache_dir())
                .unwrap()
                .flatten()
                .any(|f| f.path().extension().is_some_and(|ext| ext == "part"))
        };
        timeout(Duration::from_secs(5), async {
            while !has_part() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        queue
            .control(TaskAction::Pause, Some("BVdemo".into()))
            .await
            .unwrap();
        wait_for(&db, "paused").await;
        assert_eq!(db.downloads().unwrap()[0].done_pages, 1);
        assert!(!has_part());
        queue
            .control(TaskAction::Resume, Some("BVdemo".into()))
            .await
            .unwrap();
        wait_for(&db, "done").await;
        server.await.unwrap();
        let t = &db.downloads().unwrap()[0];
        // 两个 80 字节容器头也计入落盘大小，原有的 11 字节正文必须完整保留。
        assert_eq!((t.done_pages, t.bytes_done), (2, 2 * 80 + 11));
        assert_eq!(fs::read(&first).unwrap(), audio_sample(b"first"));
        assert_eq!(fs::read(&second).unwrap(), audio_sample(b"second"));
        queue.control(TaskAction::ClearDone, None).await.unwrap();
        assert!(db.downloads().unwrap().is_empty());
        assert_eq!(cache.list_audio_file_names().len(), 2);
        drop(queue);
        runner.await.unwrap();
        drop(db);
        fs::remove_dir_all(root).unwrap();
    }
}
