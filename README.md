# BiliMusic

BiliMusic 是一款把 **B 站多 P 合集当作歌单** 的桌面音乐播放器。搜到一场演唱会或一张专辑后，你可以直接从喜欢的那首开始听，也可以挑几首加入自己的歌单，缓存后离线播放。

**[下载 Windows x64 安装包](https://github.com/jamesenh/bilibili-music/releases/download/v0.1.0/BiliMusic_0.1.0_x64-setup.exe)** · [所有版本](https://github.com/jamesenh/bilibili-music/releases) · [云存储设置](#云存储) · [从源码运行](#从源码运行)

![BiliMusic 音乐发现首页，包含精选合集、音乐分类、最近播放和底部播放条](docs/screenshots/discover.png)

## 主要功能

| 想做什么 | 在 BiliMusic 里怎么做 |
| --- | --- |
| 从合集中挑歌 | 按 **Ctrl+K** 搜索歌名、歌手或合集，打开选集后按曲名筛选。每个分 P 都有独立的时长、播放记录和缓存。 |
| 整理自己的歌单 | 从不同合集中勾选单曲，加入同一张本机歌单。支持调整顺序、自动去重和整张播放。登录后也能只读浏览自己的 B 站收藏夹。 |
| 离线听歌 | 播放时自动缓存音频，也可以一键缓存整张合集。在「本地缓存」里查看进度、暂停或继续任务。 |
| 在后台播放 | 支持顺序、随机、列表循环和单曲循环。用系统媒体键或托盘切歌，睡前可以设置「本首播完」或定时暂停。 |
| 换台电脑接着听 | 将歌曲、曲目信息和封面上传到自己的 Cloudflare R2 存储桶。另一台电脑连接同一目录即可直接播放，也可以按需开启自动上传。 |

## 界面预览

| 从多 P 合集中选曲 | 查看和调整播放队列 |
| :---: | :---: |
| [![在选集窗口按曲名筛选，勾选需要添加到歌单的分 P](docs/screenshots/parts.png)](docs/screenshots/parts.png) | [![侧边播放队列显示每首歌的封面、作者和时长](docs/screenshots/queue.png)](docs/screenshots/queue.png) |

截图使用当前版本的界面和离线示例数据。点击图片可查看大图。

## 安装与首次播放

1. 在 [Releases](https://github.com/jamesenh/bilibili-music/releases) 下载 Windows x64 的 `-setup.exe` 安装包。当前版本未签名，系统可能显示安全提示。
2. 打开客户端，按 **Ctrl+K** 搜索，或从「音乐发现」选择一个主题。
3. 点击封面或双击列表行开始播放。要从指定曲目开始，点击「查看选集/分 P」再选歌。

本机歌单无需登录。浏览 B 站收藏夹时，按[账号同步与检测](#账号同步与检测)中的说明导入登录状态。云存储可单独配置。

## 从源码运行

桌面客户端使用 Tauri 2、Rust、Vue 3 和 TypeScript。以下命令均在仓库根目录执行。

准备 Node.js 22.15 或更新的兼容版本、pnpm 和 Rust 工具链。Windows 还需要 Visual Studio C++ Build Tools、Windows SDK 和 WebView2。仓库保留了 `pnpm-lock.yaml` 和 `src-tauri/Cargo.lock`。

```sh
pnpm install --frozen-lockfile
pnpm tauri dev
```

`pnpm dev` 仅用于浏览器样式预览，默认地址为 `http://localhost:1420`。该模式使用演示数据和模拟播放进度，预览歌单在刷新后清空。桌面验收需要使用 WebView2 或相应平台的桌面运行时。

## 播放控制与后台运行

按 **?** 或点击标题栏的键盘图标查看快捷键。普通按键只在应用窗口内生效。输入文字、选词、操作滑块或打开弹窗时，键盘留给当前控件。按钮上的空格仍可激活该按钮。

| 操作 | 快捷键 |
| --- | --- |
| 播放或暂停 | 空格或 K |
| 上一首、下一首 | Ctrl + ← / →，macOS 可用 ⌘ + ← / → |
| 快退、快进 5 秒 | ← / → |
| 降低、提高音量 5 个百分点 | ↓ / ↑ |
| 静音或恢复音量 | M |
| 开关随机播放、切换循环模式 | S、R |
| 选中搜索框 | Ctrl + K 或 ⌘ + K |

播放超过 3 秒时，“上一首”先回到当前分 P 开头。按住方向键可连续调节进度或音量。支持 Media Session 的桌面 WebView 会向系统提供当前分 P 的曲名、作者和进度，媒体键和系统面板中可用的操作由系统与 WebView 决定。

- **Windows** 关闭窗口后保留系统托盘图标。左键显示主窗口，中键播放或暂停，右键查看曲名、切歌、调节音量或退出。
- **macOS** 点击右上角菜单栏的 BiliMusic 图标可控制播放或显示主窗口，也可从 Dock 再次打开。窗口配置使用 `backgroundThrottling: "throttle"`，让支持这项设置的 WKWebView 在隐藏后仍能处理菜单事件，同时限制后台开销。
- **彻底退出** 在系统菜单选择「退出 BiliMusic」，或按住 Shift 点击窗口关闭按钮。退出前会保存音量和播放位置。无法创建系统图标时，关闭窗口仍按原有方式退出。
- **定时暂停** 点击底栏的计时器，选择「本首播完」或 15、30、60 分钟后暂停。再次点击可查看剩余时间或取消。「本首播完」优先于循环，换到其他曲目时取消。按分钟的定时可跨曲目生效，清空队列或退出后取消。

## 我的歌单

1. 点击左侧「我的歌单」旁的 **＋** 新建歌单。名称去除首尾空白后为 1 至 60 个字符，同名歌单不能重复创建。
2. 在搜索结果、最近播放、本地缓存或自己的 B 站收藏夹点击「添加到歌单」。多 P 合集支持勾选、筛选和全选，按合集原顺序添加，重复的分 P 会自动跳过。也可以在选集、底部播放条或队列中添加单曲。
3. 打开歌单，点击「播放全部」从第一首开始，或点击曲目封面从该首开始。两种方式都会用歌单替换播放队列，保留当前播放模式。上移、下移或移除曲目后，再次从歌单播放即可使用新顺序。

歌单保存在本机，无需登录，不随账号切换，也不会写入 B 站收藏夹。添加曲目只保存分 P 信息，离线播放需要已有缓存。删除歌单需确认，当前播放队列、缓存文件和播放历史都会保留。

## 云存储

首个支持的服务是 **Cloudflare R2**。在不同电脑上连接同一个桶和目录即可共享歌曲。每台电脑分别设置访问权限和自动缓存开关，歌曲清单、歌曲资料和封面直接从云端读取，换电脑无需复制原来的曲库、缓存或配置文件。

![云存储界面，展示云端歌曲、作者、时长、文件大小和自动缓存开关](docs/screenshots/cloud.png)

上图以示例目录展示开启自动缓存后的界面。首次连接时开关默认关闭。本机歌单的排序、播放历史和播放进度不会随歌曲上传。

1. 在 Cloudflare 准备一个默认辖区的 R2 存储桶，按 [R2 的 S3 配置指南](https://developers.cloudflare.com/r2/get-started/s3/) 创建仅限该桶的访问密钥。播放需要对象只读权限，上传需要对象读写权限。无需公开桶或部署 Worker。
2. 在桌面客户端左栏打开「云存储」，填写 Cloudflare 账户 ID、桶名、Access Key ID 和 Secret Access Key。可选填目录前缀，例如 `音乐/现场`，留空访问整个桶。点击「连接云盘」后，客户端列出该目录及其子目录的歌曲。验证通过后，macOS 将连接参数和密钥保存到钥匙串，Windows 保存到当前用户的凭据管理器。密钥不写入偏好、会话、曲库或诊断日志。旧版没有保存密钥，升级后需手动连接一次。
3. 点击「上传文件」可多选本机音频。「一键上传缓存」会按当前缓存列表依次上传全部已缓存的音轨，旁边的箭头可挑选单首。**只上传你有权存储的音频**。单个文件上限为 512 MiB。上传直接写入所选目录，同名对象跳过，保留云端原件。缓存使用分 P 曲名和原缓存摘要命名，区分同一视频的不同分 P、编码和音质。
4. 上传期间可切换页面，失败后可从失败项重试，取消后续会等待当前文件完成。上传完成后自动更新列表，其他客户端写入的歌曲可用「刷新」载入。支持 MP3、M4A、AAC、FLAC、OGG、OPUS、WAV，实际可播放的编码取决于系统 WebView。
5. 点击播放图标、双击一行或选择「播放全部」即可从云盘开播并替换当前队列。播放器按需读取 1 MiB 分段，可拖动进度。分段只在临时文件中短暂保留，不写入 B 站缓存索引、历史或本机歌单。断开连接会停止云盘播放并移除队列里的云盘曲目，保留普通曲目。

下次启动时自动恢复最近一次成功连接的目录，并沿用该目录的自动缓存开关。恢复失败时可在「云存储」点击「刷新」重试，或点击「清除已保存的连接」。点击「断开并忘记」会删除本机保存的连接，不会删除云端文件。

R2 访问使用独立的 [S3 兼容接口](https://developers.cloudflare.com/r2/api/s3/api/)，只支持默认辖区的账户入口。前缀是客户端筛选范围，实际访问权限由密钥决定。单次最多读取 256 页、10 万个对象，超出时请缩小目录。列表和分段读取会产生相应的 R2 请求。

### 自动缓存播放的歌曲

连接后可在「云存储」打开「自动缓存」，默认关闭。开关按这台电脑上的服务、账户、桶和目录单独记忆。更换设备后需单独选择是否开启。开启后，B 站曲目**成功开播**时才会把对应分 P 的实际音轨、歌曲资料和可用封面排入后台上传，已命中本机缓存的曲目也适用。只播放云端歌曲、只下载没有开播或开播前取消都不会触发自动上传。不会补传之前的播放历史。

自动任务与手动上传共用串行队列。网络或权限异常会暂停后续任务，可回到「云存储」重试。关闭开关会移除尚未开始的自动任务，正在传输的曲目会等待本次上传结束。断开连接会撤销该连接的任务，云端已有内容会保留。其他电脑重新进入「云存储」或点击「刷新」即可看到新歌。

### 云端文件结构与迁移

每首歌曲独立保存，客户端按目录列举音频，不依赖某台电脑维护总歌单。这样多台电脑分别添加歌曲时不会互相覆盖整份索引。以 `现场.m4a` 为例，迁移或改名时请保持下列文件相邻并一起处理。

| 对象 | 内容 |
| --- | --- |
| `现场.m4a` | 原始音频，保留编码和文件内嵌的标签 |
| `现场.m4a.bilimusic.json` | 版本、曲名、作者、单曲时长和字节数。B 站缓存还保留视频标识、分 P、合集标题、音质和编码 |
| `现场.m4a.bilimusic.cover` | 可用封面的图片字节，支持不超过 2 MiB 的静态 JPEG、PNG、WebP。没有可用封面时显示占位图 |

手动选择的音频会通过临时文件读取内嵌标签，上传结束后释放。B 站封面只在上传时从受信图片节点读取，播放时直接从云存储取图。旧版或其他工具上传的裸音频仍可按文件名播放。若要补齐缺少的配套资料，请重新上传同名原文件或原缓存。客户端会先分段比对音频，内容一致才会补传，内容不同则跳过。没有原始资料的文件无法凭空恢复作者或封面。

## GitHub Actions 自动打包

[桌面安装包](.github/workflows/desktop.yml) 在推送到 `master`（仅改 Markdown 除外）或推送 `v*` 标签时运行，也可在 GitHub 的 Actions 页面选中「桌面安装包」手动运行。打开对应运行记录，在 Artifacts 下载并解压 `BiliMusic-Windows-x64`（NSIS 安装程序）或 `BiliMusic-macOS-arm64`（M 系列 Mac 的 DMG）。产物保留 30 天。Windows 和 macOS 独立发布，某个平台构建失败或取消时，另一个平台仍可更新自己的同名附件。master 最新提交更新与 Tauri 版本对应的已有 Release，推送匹配的版本标签时可自动创建 Release。其他分支手动构建只保留 Artifacts。

当前流程不使用开发者证书或 Apple 公证服务，系统可能显示安全提示。macOS 仅构建 Apple Silicon 版本。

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
- **缓存**。点播和缓存合集时会检查本地文件的音轨、媒体数据块和分段索引。遇到误存的网页或不完整的音频，会自动重新下载对应分 P，无需手动清空缓存。下载先写入 `.part`，校验失败时尝试备用地址，通过后才原子替换并登记索引。播放器通过受控的本地资源协议读取文件。音频 CDN 请求和跳转保留 B 站 Referer，排除 Origin 和账号 Cookie。
- **下载任务**。本地缓存页可暂停、继续、移除、批量控制及清除已完成记录。任务串行执行，失败时暂停后续任务。重启后手动继续，按实际文件跳过已完成的分 P，未完成的分 P 从头下载。
- **偏好与续播**。保存音量、静音、音质、播放模式和最近位置。启动后首次点播同一 `bvid + cid` 时恢复进度，不自动开播。
- **账号**。点击右上角头像，选择「打开 B 站」，在自己的系统默认浏览器中登录。回到客户端，手动粘贴包含 `SESSDATA` 的 Cookie 并点击「保存并登录」。验证成功后显示昵称、头像和只读收藏夹列表。
- **我的 B 站收藏夹**。登录后可打开本人创建的公开和私密收藏夹，翻页、选曲、播放或加入本机歌单。小锁表示该收藏夹在 B 站是私密的。客户端使用当前登录态只读访问，不会更改收藏夹的内容或公开状态。
- **收藏夹显示**。点击侧栏「B 站收藏夹」旁的铅笔，勾选要显示的收藏夹，再点「保存」。可先点「全不选」再勾选少数几项。全部隐藏后仍可通过铅笔或「已全部隐藏，编辑」恢复。设置按账号保存在本机，刷新和重启后仍有效，新增收藏夹默认显示。
- **诊断**。侧栏「日志管理」可打开目录或导出 ZIP。仅记录固定事件和数值，保留当天与之前七份日文件。默认级别为 INFO，可在配置中修改 `log_level` 并重启。导出包写入系统下载目录，目录不可用时回退到日志目录。

### 账号同步与检测

- 「打开 B 站」只请求系统默认浏览器打开首页。浏览器已登录时可直接手动导入，客户端不会读取浏览器资料或剪贴板，也不会在关闭弹窗时关闭浏览器。
- 可以粘贴 Cookie 值或带 `Cookie:` 前缀的请求头。只保留只读请求需要的会话和设备标识。点击「切换账号」可重新导入，验证或保存失败时原会话保持不变。
- 启动后自动检测账号状态，已有会话每 15 分钟复查一次，也可以在账号弹窗中点击「检测账号状态」。网络异常时保留上次资料并提示状态待确认。官网确认过期后停止定时复查，清空界面上的账号和收藏夹，重新登录或退出均可。
- 会话以**明文 JSON** 保存在本机。弹窗中显示实际路径，点击「退出登录」会删除客户端会话文件，不影响浏览器。不要分享会话文件或把凭据写进日志、命令行和版本库。

### 本机数据

Windows 上的用户数据仍使用下列位置。更新客户端或移动项目无需复制、清空或重建用户数据。

| 内容 | 位置 |
| --- | --- |
| 曲库、自定义歌单、缓存索引、下载任务及历史 | `%APPDATA%\BiliMusic\library.db` |
| 播放偏好、各账号的收藏夹显示设置及各云存储目录的自动缓存开关 | `%APPDATA%\BiliMusic\config.json` |
| 登录会话 | `%APPDATA%\BiliMusic\session.json` |
| 本地音频 | `%LOCALAPPDATA%\BiliMusic\Cache` |
| 桌面日志 | `%LOCALAPPDATA%\BiliMusic\Logs\Rust` |

保留 SQLite 第 3 版曲库的原有表和缓存键格式，首次启动时自动增加 `local_playlists` 与 `local_playlist_tracks` 两张表。文件名摘要包含视频标识、分 P 的 `cid`、音质及编码，保证多 P 或不同编码互不覆盖。

## 工程结构

| 入口 | 职责 |
| --- | --- |
| [src/App.vue](src/App.vue)、[src/components/](src/components/) | 桌面布局、搜索、发现、曲库、任务、账号和播放器控件 |
| [src/stores/](src/stores/)、[src/utils/](src/utils/) | Pinia 播放状态、队列决策、导航与格式化 |
| [usePlaybackControls.ts](src/composables/usePlaybackControls.ts)、[mediaSession.ts](src/services/mediaSession.ts) | 主窗口键盘操作、系统媒体键与播放信息同步 |
| [playback_tray.rs](src-tauri/src/playback_tray.rs)、[tray_state.rs](src-tauri/src/tray_state.rs) | 原生播放菜单、主窗口留存与恢复、系统菜单文案 |
| [useAccount.ts](src/composables/useAccount.ts)、[system_browser.rs](src-tauri/src/system_browser.rs) | 账号检测、手动导入和系统默认浏览器启动 |
| [usePlaylists.ts](src/composables/usePlaylists.ts)、[playlists.rs](src-tauri/src/db/playlists.rs) | 本机歌单的读取、编辑、曲目顺序和 SQLite 事务 |
| [R2Page.vue](src/components/R2Page.vue)、[useR2Drive.ts](src/composables/useR2Drive.ts)、[r2](src-tauri/src/r2/) | 云存储入口、私有桶连接、S3 签名、云端清单、自动与手动上传及受控播放 |
| [cloud_library.rs](src-tauri/src/cloud_library.rs)、[cloud_media.rs](src-tauri/src/cloud_media.rs) | 服务商无关的云端歌曲资料格式、音频标签提取和封面校验 |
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

默认测试使用本地样本和回环服务，不访问真实账号。以下验收默认忽略，请分别按需运行。

### Windows 账号登录

先执行 `pnpm build`。桌面账号测试使用隔离会话和回环接口，不读取真实账号。

- 在桌面账号弹窗粘贴动态生成的临时标记，验证手动导入、收藏夹刷新、公开与私密收藏夹切换、私密收藏夹翻页、取消编辑、全部隐藏与恢复、隐藏当前项后的导航、设置保存、状态复查和登出。运行 `cargo test --locked --manifest-path src-tauri/Cargo.toml --test account_sync_smoke -- --ignored`。
- 点击「打开 B 站」，用启动器替身检查成功和失败提示，确认不会新建登录窗口或保存账号。运行 `cargo test --locked --manifest-path src-tauri/Cargo.toml --test account_window_smoke -- --ignored`。
- 单独验证系统启动时，运行 `cargo test --locked --manifest-path src-tauri/Cargo.toml --lib system_browser::tests::opens_real_default_browser -- --ignored --exact`。这会用默认浏览器打开 B 站首页，只检查系统是否接受请求，不检查网页内容或登录状态。

### Windows 桌面播放

先执行 `pnpm build`，准备一份至少 4 秒的本地 M4A 测试音频。在 PowerShell 中指定它的实际路径。测试在隔离曲库和缓存中启动最小尺寸的 WebView2 窗口，短暂播放第二 P，检查快捷键、输入保护、定时面板、托盘留存、后台播放事件、窗口恢复、历史及退出时保存的音量和续播位置。原生鼠标点击、硬件媒体键与 macOS 菜单栏仍需在对应设备上手动验收。

```powershell
$env:BILIMUSIC_TEST_M4A = (Resolve-Path ./src-tauri/target/desktop-probe.m4a).Path
cargo test --locked --manifest-path src-tauri/Cargo.toml --test desktop_smoke -- --ignored --nocapture
```

使用同一个 `BILIMUSIC_TEST_M4A` 单独运行 `cargo test --locked --manifest-path src-tauri/Cargo.toml --test playlist_smoke -- --ignored --nocapture`。测试通过真实窗口创建歌单、加入同一视频的两个分 P、调整顺序并播放，随后检查移除、改名和删除操作，以及队列、历史和缓存是否保留。

### Windows 云存储

先执行 `pnpm build` 并按上节设置 `BILIMUSIC_TEST_M4A`，单独运行 `cargo test --locked --manifest-path src-tauri/Cargo.toml --test r2_smoke -- --ignored --nocapture`。使用调试构建的 WebView2、隔离曲库和本机回环桶，验证异机歌曲资料与封面、手动上传、同名跳过、多片文件上传、点播、跨段拖动、断开和跨页面的自动缓存。测试使用动态生成的占位凭据，不连接真实 R2 或 B 站账号。

### 只读账号与网络

- `account_smoke` 需要明确授权使用本机已有会话，检查登录状态、收藏夹列表和首个非空公开收藏夹。使用 `cargo test --locked --manifest-path src-tauri/Cargo.toml --test account_smoke -- --ignored`。
- `live_smoke` 需要外网连接，使用隔离目录检查搜索、分 P 详情、音轨解析、下载、索引与二次缓存命中。仅在具备相应媒体使用权限时运行。

开发约束、数据边界和交付要求见 [AGENTS.md](AGENTS.md)。
