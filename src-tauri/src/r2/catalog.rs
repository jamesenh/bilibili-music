//! 从同一云存储目录重建歌曲清单，所有图片请求都要命中本次连接的对象白名单。

use std::{collections::HashMap, sync::Arc};

use futures_util::{stream, StreamExt};
use ring::digest;
use tauri::http::{header, Method, Request, Response};
use tokio::sync::Mutex;

use super::{sign::hex, Object, R2Client, R2Drive, R2Status, R2Track};
use crate::{
    cloud_library::{SongInfo, COVER_SUFFIX, INFO_SUFFIX, MAX_INFO},
    cloud_media::{cover_mime, MAX_COVER_BYTES},
};

/// 同一连接刷新时只复用服务器确认未变动的资料，不在本机持久化任何云端索引。
struct Note {
    /// 云端 JSON 的版本标识。
    etag: String,
    /// 配套音频的字节数。
    size: u64,
    /// 已通过字段和长度检查的曲目信息。
    song: SongInfo,
}

/// 一次完整分页后统一替换授权表，失败时原清单仍然可用。
pub(super) struct Catalog {
    /// 仅允许使用后端亲自列出的音频。
    pub(super) objects: HashMap<String, Object>,
    /// 只允许读取已和歌曲配对的云端封面，标识随当前连接变化。
    covers: HashMap<String, Object>,
    /// 按曲目标识保存的非持久资料，刷新时遵从远端版本。
    notes: HashMap<String, Arc<Note>>,
    /// 连接时已经验证完整清单，紧随其后的页面读取无需重复请求。
    pub(super) initial: Option<Vec<R2Track>>,
}

impl Catalog {
    /// 直接以远端所有音频为清单，失效的单条资料只影响对应曲目，保留无配套文件的旧歌。
    pub(super) async fn load(
        status: &R2Status,
        connection: &str,
        client: &R2Client,
        previous: Option<&Mutex<Catalog>>,
    ) -> Result<Self, String> {
        let listing = client.list().await?;
        let mut objects = HashMap::new();
        let mut extras = HashMap::new();
        let mut tracks = Vec::new();
        for object in listing {
            if let Some(track) = status.track(&object.key, object.size) {
                if objects.insert(track.id.clone(), object).is_none() {
                    tracks.push(track);
                }
            } else if object.size > 0
                && (object.key.ends_with(INFO_SUFFIX) || object.key.ends_with(COVER_SUFFIX))
            {
                extras.insert(object.key.clone(), object);
            }
        }
        let prior = match previous {
            Some(catalog) => catalog.lock().await.notes.clone(),
            None => HashMap::new(),
        };
        let mut notes = HashMap::new();
        let mut covers = HashMap::new();
        // 固定并发，避免大型曲库同时打开数千个连接。封面只在页面实际展示时读取。
        let mut pending = Vec::new();
        for (index, track) in tracks.iter_mut().enumerate() {
            if let Some(image) = extras.remove(&format!("{}{COVER_SUFFIX}", track.key)) {
                if image.size <= MAX_COVER_BYTES as u64 {
                    let key = format!("{connection}/{}/{}", track.id, image.etag);
                    let id = hex(digest::digest(&digest::SHA256, key.as_bytes()).as_ref());
                    covers.insert(id.clone(), image);
                    track.cover_id = Some(id);
                }
            }
            if let Some(info) = extras.remove(&format!("{}{INFO_SUFFIX}", track.key)) {
                if info.size <= MAX_INFO {
                    pending.push((index, info, track.size_bytes, prior.get(&track.id).cloned()));
                }
            }
        }
        let mut requests = stream::iter(pending)
            .map(|(index, object, size, old)| async move {
                if let Some(note) = old.filter(|n| n.size == size && n.etag == object.etag) {
                    return Some((index, note));
                }
                let data = client.get_range(&object, 0, object.size - 1).await.ok()?;
                let song = SongInfo::decode(&data, size)?;
                Some((
                    index,
                    Arc::new(Note {
                        etag: object.etag,
                        size,
                        song,
                    }),
                ))
            })
            .buffer_unordered(6);
        while let Some(result) = requests.next().await {
            if let Some((index, note)) = result {
                let track = &mut tracks[index];
                if !note.song.title.is_empty() {
                    track.title.clone_from(&note.song.title);
                }
                track.artist.clone_from(&note.song.artist);
                track.duration = note.song.duration;
                notes.insert(track.id.clone(), note);
            }
        }
        Ok(Self {
            objects,
            covers,
            notes,
            initial: Some(tracks),
        })
    }

    /// 已完整登记的歌曲无需补传资料；没有资料时仅允许随后核对同一文件的字节。
    pub(super) fn missing_info(&self, id: &str) -> Option<Object> {
        if self.notes.contains_key(id) {
            None
        } else {
            self.objects.get(id).cloned()
        }
    }

    /// 另一台电脑已传过完整资料时，自动任务无需再次发送音频，手动上传仍由云端条件写入裁决。
    pub(super) fn already_shared(&self, id: &str, size: u64) -> bool {
        self.notes.get(id).is_some_and(|note| note.size == size)
    }
}

impl R2Drive {
    /// 只处理本地协议中的图片标识，外部链接、任意对象键和过期连接均不能读取图片。
    pub async fn serve_cover(&self, request: Request<Vec<u8>>) -> Response<Vec<u8>> {
        let missing = || {
            Response::builder()
                .status(404)
                .body(Vec::new())
                .expect("固定状态码有效")
        };
        if request.method() != Method::GET {
            return missing();
        }
        let Ok(session) = self.session().await else {
            return missing();
        };
        let id = request.uri().path().strip_prefix('/').unwrap_or_default();
        let Some(image) = session.catalog.lock().await.covers.get(id).cloned() else {
            return missing();
        };
        let bytes = session
            .run(async {
                let _slot = session
                    .images
                    .acquire()
                    .await
                    .map_err(|_| "封面读取已停止")?;
                session.client.get_range(&image, 0, image.size - 1).await
            })
            .await;
        let Ok(bytes) = bytes else { return missing() };
        let Some(mime) = cover_mime(&bytes) else {
            return missing();
        };
        Response::builder()
            .header(header::CACHE_CONTROL, "no-store")
            .header(header::CONTENT_TYPE, mime)
            .header("X-Content-Type-Options", "nosniff")
            .body(bytes)
            .expect("已校验的图片类型有效")
    }
}
