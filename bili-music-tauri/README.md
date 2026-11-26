# BiliMusic的Rust/Tauri迁移

本目录是BiliMusic的Rust/Tauri桌面客户端，采用Tauri 2、Rust、Vue 3、TypeScript和Pinia。
Python/PySide6工程仍保留在仓库根目录，用于对照既有行为与数据互通。

## 代码结构

- `src/components/`：无边框标题栏（含持久化搜索历史）、侧边栏、曲目列表、底栏播放条、队列抽屉、分P选择弹窗与账号弹窗。
- `src/services/tauriBridge.ts`：前端与Tauri命令的唯一边界；浏览器预览回退到演示数据。
- `src/stores/player.ts`、`src/utils/playbackLogic.ts`：播放与队列状态机（含切歌世代令牌防串台、4种播放模式、实时音量/静音同步），通过Tauri `asset://` 协议播放本地缓存 `.m4a` 文件。
- `src-tauri/src/models.rs`：纯数据模型（统一 `camelCase` 序列化契约）、标题清洗、HTTPS升级、SHA-1缓存键与路径安全校验。
- `src-tauri/src/parser.rs`：B站接口纯JSON解析函数，零网络与Tauri依赖，支持固定样本离线单测。
- `src-tauri/src/client.rs`、`api.rs`：异步HTTP会话客户端（主页预热等待、800ms限速、412/429/5xx指数退避重试、音频CDN摘除 `Origin` 保留 `Referer`）与详情内存缓存。
- `src-tauri/src/cache.rs`、`db.rs`、`session.rs`：含 `cid` 与 `codec` 的SHA-1音频缓存（并发单飞、零字节拒绝、失败/取消自动清理 `.part`、备用CDN回退）、与Python版schema（`user_version=3`）互通的sqlite曲库（支持路径注入与旧表迁移）、以及明文 `session.json` 原子落盘（POSIX `0o600`、登出删盘失败显式报错）。
- `src-tauri/src/resolver.rs`：音频解析与缓存编排状态机（补详情 → 索引/盲查快路径 → playurl → 下载 → 写索引），支持切歌立即取消旧任务。
- `src-tauri/src/commands.rs`、`lib.rs`：Tauri命令注册、启动预热与 `asset_protocol_scope` 动态授权；`capabilities/default.json` 提供Tauri 2无边框窗口拖拽与控制权限。

依赖方向为：界面 → 桥接 → Tauri命令 → 解析状态机/接口/存储 → 纯解析与模型。纯模型、解析函数与存储模块均支持路径/配置注入，不依赖界面或Tauri运行时。

## 本地运行与验证

需要Node.js 22或更新的兼容版本、pnpm、Rust工具链。Windows桌面编译还需要Visual Studio C++ Build Tools及WebView2。
依赖版本以 `pnpm-lock.yaml`、`src-tauri/Cargo.lock` 为准，两个锁文件均纳入版本控制。

```bash
cd bili-music-tauri
pnpm install --frozen-lockfile

# 前端类型检查与生产构建
pnpm build

# 前端播放队列纯逻辑单元测试（使用 Node 原生 test runner）
node --test tests/playbackLogic.test.ts

# Rust 离线单元测试与格式/Lint检查（全量沙箱路径，不触网、不碰真实用户目录）
cargo fmt --check --manifest-path src-tauri/Cargo.toml
cargo clippy --locked --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings
cargo test --locked --manifest-path src-tauri/Cargo.toml

# Rust 真实 B 站网络端到端冒烟测试（使用临时沙箱目录，覆盖搜索→分P→playurl→下载→索引→二次零网络命中）
cargo test --locked --manifest-path src-tauri/Cargo.toml --test live_smoke -- --ignored --nocapture

# 启动真实桌面客户端
pnpm tauri dev

# 构建 Release 桌面可执行文件（或去掉 --no-bundle 构建安装包）
pnpm tauri build --no-bundle
```

浏览器预览（`pnpm dev`，默认 `http://localhost:1420`）仅用于界面样式调试，使用演示数据和模拟进度，不能替代真实桌面客户端验证。

## 依赖变更说明

为启用 Tauri 2 官方本地音频 `asset://` 协议（含 HTML `<audio>` 进度拖拽必需的 HTTP Range 206 支持），在 `src-tauri/Cargo.toml` 中为既有 `tauri` 依赖开启了内置特性 `protocol-asset`（`Cargo.lock` 仅随之引入 Tauri 内部可选依赖 `http-range 0.1.6`，未新增任何项目级直接依赖或 npm 依赖）。

## 最新全链路验收记录（2026-11-26，Windows）

- `pnpm build`（`vue-tsc && vite build`）：通过。
- `node --test tests/playbackLogic.test.ts`：5/5 通过。
- `cargo fmt --check`：通过。
- `cargo clippy --locked --all-targets -- -D warnings`：零警告通过。
- `cargo test --locked`（`src-tauri/`）：28 个离线单元测试全部通过（含模型契约、全量接口解析、本地 Mock 预热等待与 412 重试、缓存并发单飞/0字节清理/备用CDN、Python `library.db` 互通与旧表迁移、会话原子覆盖、切歌取消隔离），1 个 `live_smoke` 默认忽略。
- `cargo test --locked --test live_smoke -- --ignored --nocapture`：真实连 B 站接口通过（搜索 29 条 → 补详情拿真实 `cid` → `playurl` 流式下载 2.2 MB `.m4a` 落盘 → sqlite 索引验证 → 二次点播零网络秒命中缓存）。
- `pnpm tauri build --no-bundle`：Release 构建成功生成 `src-tauri/target/release/bili-music.exe`，并完成实机拉起主窗口冒烟验证。
- 尚未覆盖项：带真实账号 Cookie 的在线登录/收藏夹实网交互与 macOS/Linux 平台实机构建（POSIX `0o600` 权限已按条件编译实现，待对应平台复核）。
