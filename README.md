# BiliMusic

BiliMusic 是一款基于 Tauri 2、Rust、Vue 3 和 TypeScript 的 B 站音乐桌面客户端。可以搜索音乐视频，把多 P 合集当作歌单，按分 P 选曲、缓存和播放。仓库根目录就是完整工程，以下命令均从这里执行。

## 快速启动

准备 Node.js 22.15 或更新的兼容版本、pnpm 和 Rust 工具链。Windows 还需要 Visual Studio C++ Build Tools、Windows SDK 和 WebView2。仓库保留了 `pnpm-lock.yaml` 和 `src-tauri/Cargo.lock`。

```sh
pnpm install --frozen-lockfile
pnpm tauri dev
```

启动桌面客户端后，按 **Ctrl+K** 搜索，点击曲目封面或双击列表行播放，点击分 P 按钮挑选合集中的单曲。发现页展示本地插画和主题搜索入口，点击横幅后先选定目标合集，再播放或缓存。最近播放、缓存及收藏夹展示实际数据。

`pnpm dev` 仅用于浏览器样式预览，默认地址为 `http://localhost:1420`。该模式使用演示数据和模拟播放进度，桌面验收需要使用 WebView2 或相应平台的桌面运行时。

## Windows 构建

```sh
# 生成独立可执行文件
pnpm tauri build --no-bundle

# 生成 Windows NSIS 安装包
pnpm tauri build --bundles nsis
```

可执行文件位于 `src-tauri/target/release/bili-music.exe`，安装包位于 `src-tauri/target/release/bundle/nsis/`。Tauri 打包会先执行 `pnpm build`，首次打包可能需要下载官方打包工具。

## 功能与数据

- **播放**。队列支持顺序、列表循环、单曲循环和随机播放。每个分 P 有独立的 `cid` 和时长。切歌会取消旧解析任务，防止过时结果覆盖当前曲目。
- **缓存**。优先从索引和磁盘查找已缓存的音轨。需要下载时先写入 `.part`，完成后原子替换并登记索引。播放器通过受控的本地资源协议读取文件。音频 CDN 请求保留 Referer，排除 Origin 和账号 Cookie。
- **下载任务**。本地缓存页可暂停、继续、移除、批量控制及清除已完成记录。任务串行执行，失败时暂停后续任务。重启后手动继续，按实际文件跳过已完成的分 P，未完成的分 P 从头下载。
- **偏好与续播**。保存音量、静音、音质、播放模式和最近位置。启动后首次点播同一 `bvid + cid` 时恢复进度，不自动开播。
- **账号**。可手动导入 Cookie 验证登录并只读浏览公开收藏夹。会话以**明文 JSON** 保存在本机，账号弹窗显示实际路径，登出会删除会话文件。不要分享该文件或把凭据写进日志、命令行和版本库。
- **诊断**。侧栏「日志管理」可打开目录或导出 ZIP。仅记录固定事件和数值，保留当天与之前七份日文件。默认级别为 INFO，可在配置中修改 `log_level` 并重启。导出包写入系统下载目录，目录不可用时回退到日志目录。

Windows 上的用户数据仍使用下列位置。更新客户端或移动项目无需复制、清空或重建用户数据。

| 内容 | 位置 |
| --- | --- |
| 曲库、缓存索引、下载任务及历史 | `%APPDATA%\BiliMusic\library.db` |
| 播放偏好 | `%APPDATA%\BiliMusic\config.json` |
| 登录会话 | `%APPDATA%\BiliMusic\session.json` |
| 本地音频 | `%LOCALAPPDATA%\BiliMusic\Cache` |
| 桌面日志 | `%LOCALAPPDATA%\BiliMusic\Logs\Rust` |

保留现有 SQLite 第 3 版表结构和缓存键格式。文件名摘要包含视频标识、分 P 的 `cid`、音质及编码，保证多 P 或不同编码互不覆盖。

## 工程结构

| 入口 | 职责 |
| --- | --- |
| [src/App.vue](src/App.vue)、[src/components/](src/components/) | 桌面布局、搜索、发现、曲库、任务、账号和播放器控件 |
| [src/stores/](src/stores/)、[src/utils/](src/utils/) | Pinia 播放状态、队列决策、导航与格式化 |
| [src/services/tauriBridge.ts](src/services/tauriBridge.ts)、[src/types/](src/types/) | Tauri 命令调用与前后端数据契约 |
| [src-tauri/src/lib.rs](src-tauri/src/lib.rs)、[commands.rs](src-tauri/src/commands.rs) | 依赖组装、桌面命令和本地音频授权 |
| [src-tauri/src/](src-tauri/src/) | 模型与解析、HTTP 客户端、音频解析、串行下载及本地存储 |
| [tests/](tests/)、[src-tauri/tests/](src-tauri/tests/) | 前端回归和桌面、账号、网络集成测试。Rust 单元测试位于对应模块内 |

## 验证

```sh
node --test tests/*.test.ts
pnpm build
cargo fmt --check --manifest-path src-tauri/Cargo.toml
cargo clippy --locked --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings
cargo test --locked --manifest-path src-tauri/Cargo.toml
```

默认测试使用本地样本和回环服务，不访问真实账号。以下三项验收默认忽略，请分别按需运行。

### Windows 桌面播放

先执行 `pnpm build`，准备一份至少 4 秒的本地 M4A 测试音频。在 PowerShell 中指定它的实际路径。测试在隔离的曲库和缓存中启动 WebView2，短暂播放音频，检查第二 P 的播放进度、历史和续播位置后退出。

```powershell
$env:BILIMUSIC_TEST_M4A = (Resolve-Path ./src-tauri/target/desktop-probe.m4a).Path
cargo test --locked --manifest-path src-tauri/Cargo.toml --test desktop_smoke -- --ignored --nocapture
```

### 只读账号与网络

- `account_smoke` 需要明确授权使用本机已有会话，检查登录状态、收藏夹列表和首个非空公开收藏夹。使用 `cargo test --locked --manifest-path src-tauri/Cargo.toml --test account_smoke -- --ignored`。
- `live_smoke` 需要外网连接，使用隔离目录检查搜索、分 P 详情、音轨解析、下载、索引与二次缓存命中。仅在具备相应媒体使用权限时运行。

开发约束、数据边界和交付要求见 [AGENTS.md](AGENTS.md)。
