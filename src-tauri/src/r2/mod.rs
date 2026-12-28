//! 管理进程内的 R2 连接、清单和一次性播放授权，与 B 站会话、下载及缓存索引隔离。

mod catalog;
mod client;
mod model;
mod parser;
mod playback;
mod sign;
#[cfg(test)]
mod tests;
mod upload;
mod vault;

use std::{future::Future, sync::Arc};

use ring::rand::{SecureRandom, SystemRandom};
use tokio::sync::{watch, Mutex};

use crate::config::Config;
use catalog::Catalog;
use client::{Object, R2Client};
pub use model::{CloudConnection, R2Audio, R2Config, R2Status, R2Track};
use playback::Playing;
pub use playback::PROTOCOL;

/// 生成一次性资源名，避免对象键、绝对路径或会话凭据出现在本地协议地址中。
fn nonce() -> Result<String, String> {
    let mut bytes = [0u8; 16];
    SystemRandom::new()
        .fill(&mut bytes)
        .map_err(|_| "无法分配云盘资源标识")?;
    Ok(sign::hex(&bytes))
}

/// 创建仅当前进程持有的临时句柄，供播放分段和用户文件的标签探测共用。
/// Windows 在最后一个句柄关闭时删除，POSIX 创建后立即解除目录项，不发布为本地缓存。
async fn private_file() -> Result<tokio::fs::File, String> {
    let path = std::env::temp_dir().join(format!("bilimusic-{}.part", nonce()?));
    let mut options = tokio::fs::OpenOptions::new();
    options.create_new(true).read(true).write(true);
    #[cfg(windows)]
    options.custom_flags(0x04000000); // FILE_FLAG_DELETE_ON_CLOSE
    #[cfg(unix)]
    options.mode(0o600);
    let file = options
        .open(&path)
        .await
        .map_err(|_| "无法创建临时音频，请检查目录权限和可用空间")?;
    #[cfg(not(windows))]
    tokio::fs::remove_file(&path)
        .await
        .map_err(|_| "无法保护临时音频")?;
    Ok(file)
}

/// 仅保留在 Rust 进程内的连接，断开时同时中止其在途网络请求。
struct Session {
    /// 独立的 R2 客户端，绝不复用 B 站 Cookie。
    client: R2Client,
    /// 不含凭据的可见配置。
    status: R2Status,
    /// 同一目录重连时也分配新标识，旧的自动任务不得跨连接。
    id: String,
    /// 自动缓存偏好修改按顺序落盘，后台上传必须核对此开关。
    auto_cache: Mutex<bool>,
    /// 图片并发独立限流，避免长列表阻塞播放器的分段请求。
    images: tokio::sync::Semaphore,
    /// 最新一次完整的分页结果。
    catalog: Mutex<Catalog>,
    /// 刷新请求串行执行，点播仍能使用上次成功的清单。
    refresh: Mutex<()>,
    /// 断开后即使刚开始等待的任务也会立即收到取消信号。
    closed: watch::Sender<bool>,
    /// 同一连接最多允许一个正在接收系统文件选择器分片的上传。
    upload: Mutex<Option<upload::FileUpload>>,
    /// 外部文件与本地缓存共享一个上传名额，不影响前台播放。
    slot: Arc<tokio::sync::Semaphore>,
}

impl Session {
    /// 旧连接终止时丢弃未完成的请求和响应，禁止跨桶复用。
    async fn run<T>(&self, task: impl Future<Output = Result<T, String>>) -> Result<T, String> {
        let mut stop = self.closed.subscribe();
        tokio::select! {
            biased;
            _ = stop.wait_for(|closed| *closed) => Err("云盘连接已断开".into()),
            result = task => result,
        }
    }
}

/// 变更连接、替换点播授权和撤销授权在同一把短锁内完成。
#[derive(Default)]
struct State {
    /// 最新的连接尝试序号，断开也会使未返回的登录失效。
    generation: u64,
    /// 校验通过后才允许替换原连接。
    session: Option<Arc<Session>>,
    /// WebView 同时只能读取一首已明确选择的音频。
    playing: Option<Arc<Playing>>,
}

impl State {
    /// 取消切歌前仍在等待网络的区间读取。
    fn cancel(&mut self) {
        if let Some(active) = self.playing.take() {
            active.cancel();
        }
    }

    /// 在更换账户或断开前同时撤销旧请求和本地文件授权。
    fn clear(&mut self) {
        self.cancel();
        if let Some(old) = self.session.take() {
            old.closed.send_replace(true);
        }
    }
}

/// 桌面云存储只保存最近验证成功的连接参数。播放授权和连接标识每次重新生成。
#[derive(Default)]
pub struct R2Drive {
    /// 网络等待均在此锁之外进行，断开操作不受在途请求阻塞。
    state: Mutex<State>,
    /// 与播放器共用原子合并配置。独立回环测试可选择不提供设置文件。
    config: Option<Arc<Config>>,
    /// 正式桌面端的凭据库，独立测试和预览默认不接触系统条目。
    vault: Option<Arc<dyn vault::Vault>>,
    /// 串行化系统读写与连接提交，网络请求期间释放，不阻塞播放授权查询。
    commit: Mutex<()>,
    /// 启动与打开页面可能同时查询状态，同一次恢复只加载一份清单。
    restoring: Mutex<()>,
    /// 仅调试构建的原生测试入口能注入回环端口，桌面命令没有地址参数。
    #[cfg(any(test, debug_assertions))]
    pub(super) port: std::sync::OnceLock<u16>,
}

impl R2Drive {
    /// 注入桌面端现有的配置实例，避免后台保存进度时覆盖用户的选择。
    pub fn with_config(config: Arc<Config>) -> Self {
        Self {
            config: Some(config),
            ..Self::default()
        }
    }

    /// 仅由正式应用入口启用，注入回环服务的测试不能意外读取或替换真实凭据。
    pub(crate) fn with_system_vault(mut self) -> Self {
        self.vault = vault::system();
        self
    }

    /// 获取当前操作绑定的连接，禁止自动回退到其他桶或 B 站。
    async fn session(&self) -> Result<Arc<Session>, String> {
        self.state
            .lock()
            .await
            .session
            .clone()
            .ok_or_else(|| "请先连接 R2 云盘".into())
    }

    /// 只返回可展示的目标与开关，不提供读取凭据的接口。
    pub async fn status(&self) -> Option<CloudConnection> {
        let session = self.session().await.ok()?;
        let auto_cache = *session.auto_cache.lock().await;
        Some(CloudConnection {
            location: session.status.clone(),
            connection_id: session.id.clone(),
            auto_cache,
        })
    }

    /// 只允许对界面正在显示的连接变更授权，关闭时不再接受新的自动上传。
    pub async fn set_auto_cache(&self, connection_id: &str, enabled: bool) -> Result<(), String> {
        let session = self.session().await?;
        if session.id != connection_id {
            return Err("云存储连接已更换，请刷新后重试".into());
        }
        let config = self.config.clone().ok_or("无法保存云存储设置")?;
        let mut choice = session.auto_cache.lock().await;
        let destination = session.status.destination_id();
        tokio::task::spawn_blocking(move || config.save_cloud_auto_cache(&destination, enabled))
            .await
            .map_err(|_| "保存云存储设置中断")?
            .map_err(|_| "保存云存储设置失败，请检查本机配置")?;
        *choice = enabled;
        Ok(())
    }

    /// 启动时恢复上一次成功连接。未配置返回空值，系统拒绝或网络失败保留原凭据，可刷新重试。
    pub async fn restore(&self) -> Result<Option<CloudConnection>, String> {
        let _restoring = self.restoring.lock().await;
        let guard = self.commit.lock().await;
        if let Some(current) = self.status().await {
            return Ok(Some(current));
        }
        let Some(vault) = self.vault.clone() else {
            return Ok(None);
        };
        let generation = self.state.lock().await.generation;
        let saved = tokio::task::spawn_blocking(move || {
            vault.read()?.map(|data| vault::decode(&data)).transpose()
        })
        .await
        .map_err(|_| "读取 R2 连接中断")?
        .map_err(|_| "无法读取已保存的 R2 连接，请检查系统凭据库权限或重新连接")?;
        drop(guard);
        let Some(config) = saved else {
            return Ok(None);
        };
        self.establish(config, generation, false).await.map(Some)
    }

    /// 手动连接优先于正在恢复的连接，验证失败保留先前可用的配置与点播授权。
    pub async fn connect(&self, config: R2Config) -> Result<CloudConnection, String> {
        let generation = {
            let _guard = self.commit.lock().await;
            let mut state = self.state.lock().await;
            state.generation += 1;
            state.generation
        };
        self.establish(config, generation, true).await
    }

    /// 使用完整目录验证凭据。仅手动连接写入系统凭据库，恢复时避免反复修改钥匙串访问权限。
    async fn establish(
        &self,
        mut config: R2Config,
        generation: u64,
        save: bool,
    ) -> Result<CloudConnection, String> {
        let status = config.validate()?;
        #[cfg(not(any(test, debug_assertions)))]
        let client = R2Client::new(&config)?;
        #[cfg(any(test, debug_assertions))]
        let client = match self.port.get() {
            Some(port) => R2Client::with_endpoint(&config, &format!("http://127.0.0.1:{port}"))?,
            None => R2Client::new(&config)?,
        };
        let pending = self
            .vault
            .clone()
            .filter(|_| save)
            .map(|vault| (vault, vault::encode(&config)));
        drop(config);
        let id = nonce()?;
        let catalog = Catalog::load(&status, &id, &client, None).await?;
        let destination = status.destination_id();
        let auto_cache = if let Some(preferences) = self.config.clone() {
            tokio::task::spawn_blocking(move || preferences.cloud_auto_cache(&destination))
                .await
                .unwrap_or(false)
        } else {
            false
        };
        // 校验期间允许切换账户或断开。提交时串行核对世代、保存和替换，防止旧结果覆盖新凭据。
        let _guard = self.commit.lock().await;
        let state = self.state.lock().await;
        // 手动连接也可能早于恢复请求开始、先于它完成，此时两者世代相同，不能再覆盖已生效的连接。
        if generation != state.generation || (!save && state.session.is_some()) {
            return Err("本次云盘连接已取消".into());
        }
        drop(state);
        if let Some((vault, data)) = pending {
            tokio::task::spawn_blocking(move || vault.write(&data))
                .await
                .map_err(|_| "保存 R2 连接中断")?
                .map_err(|_| "无法保存 R2 连接，请检查系统凭据库权限后重试")?;
        }
        let mut state = self.state.lock().await;
        state.clear();
        state.session = Some(Arc::new(Session {
            client,
            status: status.clone(),
            id: id.clone(),
            auto_cache: Mutex::new(auto_cache),
            images: tokio::sync::Semaphore::new(4),
            catalog: Mutex::new(catalog),
            refresh: Mutex::new(()),
            closed: watch::channel(false).0,
            upload: Mutex::new(None),
            slot: Arc::new(tokio::sync::Semaphore::new(1)),
        }));
        Ok(CloudConnection {
            location: status,
            connection_id: id,
            auto_cache,
        })
    }

    /// 明确断开才清除系统条目，正常退出不调用。删除失败时保留当前状态并告知用户重试。
    pub async fn disconnect(&self) -> Result<(), String> {
        let _guard = self.commit.lock().await;
        self.state.lock().await.generation += 1;
        if let Some(vault) = self.vault.clone() {
            tokio::task::spawn_blocking(move || vault.remove())
                .await
                .map_err(|_| "清除 R2 连接中断")?
                .map_err(|_| "无法清除已保存的 R2 连接，请检查系统凭据库权限后重试")?;
        }
        let mut state = self.state.lock().await;
        state.clear();
        Ok(())
    }

    /// 只取消前台点播，后台上传和 R2 列表读取仍可继续。
    pub async fn cancel(&self) {
        self.state.lock().await.cancel();
    }

    /// 进入页面时复用本次连接的校验结果，后续刷新重新请求全部分页。
    pub async fn list(&self) -> Result<Vec<R2Track>, String> {
        let session = self.session().await?;
        session
            .run(async {
                let _refresh = session.refresh.lock().await;
                if let Some(initial) = session.catalog.lock().await.initial.take() {
                    return Ok(initial);
                }
                let mut catalog = Catalog::load(
                    &session.status,
                    &session.id,
                    &session.client,
                    Some(&session.catalog),
                )
                .await?;
                let tracks = catalog.initial.take().unwrap_or_default();
                *session.catalog.lock().await = catalog;
                Ok(tracks)
            })
            .await
    }
}
