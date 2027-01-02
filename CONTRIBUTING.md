[English](./CONTRIBUTING_EN.md) | [中文](./CONTRIBUTING.md)

## Contributing to NeriPlayer Desktop / 贡献指南

感谢你愿意为 NeriPlayer Desktop 做出贡献。
本文描述**当前桌面客户端的真实实现**，请以源码和运行行为为准同步维护文档。
开发和测试请使用可恢复的数据副本。

---

### 项目定位 / Scope

- NeriPlayer Desktop 是基于 **Tauri 2、Vue 3 与 Rust** 的桌面音频播放器，
  面向 Windows、macOS 和 Linux。
- 在线内容接入网易云音乐、QQ 音乐、Bilibili、YouTube Music，以及用户自建的 Navidrome / OpenSubsonic 服务器；
  别的来源由用户自己装的模组提供。各来源的账号、搜索、取流和元数据能力并不完全相同。
- Rust 原生后端负责音频和系统操作，Vue WebView 负责界面与状态编排；
  浏览器预览不能替代桌面运行验证。
- 数据默认保存在本地。GitHub / WebDAV 同步是可选能力，
  同步歌单、收藏、历史、统计等元数据，不上传音频文件。
- 云同步与一起听需要维护 Android 兼容性。一起听服务端位于
  [Android 仓库](https://github.com/cwuom/NeriPlayer)的 `np-submodule/NeriPlayer-LTW`，
  不包含在本仓库中。

---

### 文档地图 / Documentation Map

维护文档时建议按用途拆开看：

- [README.md](README.md) / [README_EN.md](README_EN.md)
  - 面向用户，说明能做什么、怎么安装、怎么开始用。配图由 `docs/images/readme/` 里的 `draw.py` 和 `compose.py` 生成。
- [docs/user-guide.md](docs/user-guide.md) / [docs/user-guide_EN.md](docs/user-guide_EN.md)
  - 面向用户，说明每项功能的细节、限制、同步与隐私，以及打不开时的排查方法。
- [docs/local-lyrics-api.md](docs/local-lyrics-api.md) / [docs/local-lyrics-api_EN.md](docs/local-lyrics-api_EN.md)
  - 面向其他歌词软件的开发者，说明怎么读取当前歌曲、进度和歌词。
- [CONTRIBUTING.md](CONTRIBUTING.md) / [CONTRIBUTING_EN.md](CONTRIBUTING_EN.md)
  - 面向开发者，说明环境、模块、扩展方式、验证和提交要求。
- [src-tauri/crates/neri-neural/README.md](src-tauri/crates/neri-neural/README.md)
  - 卡拉 OK 与逐字对齐的推理运行库：构建、加载、打包与真模型测试。
- [src-tauri/crates/neri-playback/native/ffmpeg/README.md](src-tauri/crates/neri-playback/native/ffmpeg/README.md)
  - 说明共享库准备、运行时加载、安装包配置、解码测试与分发许可。
- [src-tauri/crates/neri-playback/native/dsp/README.md](src-tauri/crates/neri-playback/native/dsp/README.md)
  - 说明音效引擎的桌面接口、参数用法与原生测试。
- [src-tauri/crates/neri-mod/README.md](src-tauri/crates/neri-mod/README.md)
  - 模组系统的内部结构与约束。写模组的文档在 Android 仓库的 [docs/mod](https://github.com/cwuom/NeriPlayer/tree/master/docs/mod)。
- [NeriPlayer-Core](https://github.com/cwuom/NeriPlayer-Core)（子模块 `vendor/NeriPlayer-Core`）
  - 与手机端共用的 C++ 实现、模组脚本、同步字段编号和测试样本。
- [.github/workflows/](.github/workflows/)、[PR 模板](.github/PULL_REQUEST_TEMPLATE.md)
  - 说明实际 CI、测试包、发布入口和审查所需信息。
- [docs/implementation.md](docs/implementation.md) / [docs/implementation_EN.md](docs/implementation_EN.md)
  - 说明进程边界、Rust crate 划分、宿主能力注入、前端分层与质量门禁。
- [tools/quality/README.md](tools/quality/README.md)、各 crate 的 `README.md`（`src-tauri/crates/*/`）
  - 说明门禁规则与基线、各 crate 的职责与约束。
- [SECURITY.md](SECURITY.md)、[THIRD_PARTY_LICENSES.md](THIRD_PARTY_LICENSES.md)
  - 说明安全问题的报告方式，以及直接引入或改编的第三方源码与资源。
- [CODE_OF_CONDUCT.md](CODE_OF_CONDUCT.md)、[LICENSE](LICENSE)、[LICENSES/MIT.txt](LICENSES/MIT.txt)
  - 说明社区规范、当前许可和历史 MIT 声明。

前端版本和命令以 `package.json` / `pnpm-lock.yaml` 为准；Rust 版本和依赖以
`rust-toolchain.toml`、`src-tauri/Cargo.toml` / `Cargo.lock` 为准。
窗口、安全、资源与打包配置见 `src-tauri/tauri.conf.json` 和 `src-tauri/capabilities/`。

用户可感知的行为变化同步更新两份 README；开发方式、模块边界、协议、测试或发布方式变化
同步更新两份 CONTRIBUTING。不要把计划中的能力写成现有实现。

---

### 开发环境 / Development Environment

- **Git**：用于子模块和构建版本信息。
- **Node.js**：仓库 CI 使用 20，`package.json` 未声明 `engines`。
  复现 CI 时使用相同主版本；验证其他版本时记录环境。
- **pnpm**：9.15.9，由 `packageManager` 固定。
- **Rust**：1.95.0，由 `rust-toolchain.toml` 固定，使用 `minimal` profile。
- **前端**：Vue 3、Vite 6、TypeScript 5，通过项目依赖安装。
- **依赖更新**：由 Renovate 提出，规则在 `.github/renovate.json5`，三个仓库通用的部分和用法见
  [NeriPlayer-Core](https://github.com/cwuom/NeriPlayer-Core/blob/main/renovate/README_ZH.md)。
  新增的依赖如果必须和 Tauri 或 CPAL 用同一版本，在规则里写明。
- **原生构建**：Tauri 2、C++17 编译器与各平台开发库。
  无需全局安装 Tauri CLI，也不要求为编译安装系统 FFmpeg 开发包。

平台前置条件参见 [Tauri 官方文档](https://v2.tauri.app/start/prerequisites/)：

- Windows 使用 MSVC Rust 工具链、Microsoft C++ Build Tools 的桌面 C++ 工作负载与 WebView2。
  仓库的 `.cargo/config.toml` 让 MSVC 构建静态链接 C/C++ 运行库，用户不必另装 VC++ 运行库；
  自行设置 `RUSTFLAGS` 会覆盖该文件，需同时带上 `-C target-feature=+crt-static`，否则 `neri-playback` 构建会报错。
- macOS 桌面开发需要 Xcode Command Line Tools。
- Linux 需要 WebKitGTK 4.1、GTK、OpenSSL、托盘和 ALSA 开发依赖。
  Ubuntu 22.04 可参考以下命令，其他发行版需按官方文档映射包名：

  ```bash
  sudo apt-get update
  sudo apt-get install -y build-essential pkg-config curl wget file libssl-dev \
    libxdo-dev libwebkit2gtk-4.1-dev libayatana-appindicator3-dev librsvg2-dev \
    patchelf libasound2-dev
  ```

  CI 使用的完整清单在 `scripts/linux/install-build-deps.sh`，Ubuntu 22.04 上可直接运行。

构建 RPM 另需 `rpm`；FFmpeg 共享库的额外工具和目标限制见其独立文档。
如需 Clippy / rustfmt，安装 `minimal` profile 不自带的组件：

```bash
rustup component add clippy rustfmt
```

---

### 质量护栏 / Quality Guardrails

提交前请优先保护这些链路：

- **播放与异步结果**：播放请求、seek、预取、取流缓存和音频信息的 generation 校验。
  旧结果不能覆盖新曲目；需要持有音频引擎锁的重操作沿用阻塞线程派发。
- **下载与文件**：任务取消、重试、sidecar、最终文件大小、下载清单和恢复流程。
  标签修改保留副本写入、读回核验与替换，不丢失歌词、封面和 NP 元数据。
- **本地数据**：SQLite 事务、旧 JSON / localStorage 迁移、启动快照和串行写入。
  设置、凭据、媒体与文件夹索引仍有独立存储边界，不能按普通缓存清除。
- **平台 API**：保留各平台请求、签名、认证与客户端选择语义。
  mock 测试不能证明真实平台登录、搜索或取流可用。
- **旧系统的 WebKit**：macOS 的界面由系统 WebKit 渲染，10.15 只有 Safari 13。语法和 `color-mix` 由
  `tools/vite/oldWebKit.ts` 在构建时处理，样式里较新的写法由 `tools/vite/oldWebKitCss.ts` 补上旧写法，缺少的接口由 `public/webkit-compat.js` 补上；
  `webviewSyntax.test.ts` 会拦下源码里直接使用的较新接口，需要时在 `src/utils/compat/` 提供替代。
- **歌词与界面**：保护匹配结果、翻译 / 罗马字、逐字时间、偏移、点击跳转和窗口生命周期。
  复用已有菜单、快捷键、动画、封面缓存和事件清理方式。
- **界面开销**：播放时会一直运行的界面不能每帧触发排版。循环动画只改 `transform` 和 `opacity`（`styleContracts.test.ts` 会检查）；
  会和迷你播放器同时出现、又要显示播放位置的界面，用播放器的 `addPositionView` 登记下一次变化的位置，
  时钟只在那时醒来（`src/stores/player/positionFrames.ts`）；没有登记的界面单独出现时仍逐帧更新。
- **音频与系统集成**：保留解码回退、输出设备、DSP 参数和实时回调约束。
  托盘、媒体键、桌面歌词、多窗口与 IME 输入需要原生环境验收。
- **同步与一起听**：保留 ProtoBuf 字段号、三路合并、因果 token、删除记录、远端并发保护、
  房间版本和重连恢复；跨端兼容是单独的验收条件。
- **凭据与诊断**：凭据统一走 `neri_common::security`，日志不得包含 Cookie、Token、同步密码或签名 URL。
  不通过忽略错误、关闭规则或删除有效测试来掩盖问题。

前端回归在 `scripts/`，Rust 测试随模块维护。修改这些链路时先搜索相邻测试，
再补能复现问题的覆盖；验证范围应与变更风险相匹配。

---

### 快速开始 / Quick Start

1. 克隆并初始化子模块：

   ```bash
   git clone --recursive https://github.com/cwuom/NeriPlayer-Desktop.git
   cd NeriPlayer-Desktop
   ```

   已有克隆缺少子模块时，运行 `git submodule update --init --recursive`。
   Vite 直接引用 `vendor/applemusic-like-lyrics` 的 core 源码，Rust 和前端都引用 `vendor/NeriPlayer-Core`，缺少它们会使构建失败。
   `vendor/NeriPlayer-Core` 里的内容要先在 [NeriPlayer-Core](https://github.com/cwuom/NeriPlayer-Core) 提 PR，合并后再把子模块移到它的 `main` 上的新提交。
   路径由 `.cargo/config.toml` 的 `NERI_CORE_DIR` 统一给出。要试还没合并的改动，直接在 `vendor/NeriPlayer-Core` 里检出那个分支，不要提交指向它的指针。

2. 使用固定版本的 pnpm 安装依赖：

   ```bash
   pnpm install --frozen-lockfile
   ```

   已有 Corepack 的环境可先运行 `corepack enable`，否则按 pnpm 官方说明准备对应版本。

3. 启动桌面调试版：

   ```bash
   pnpm tauri dev
   ```

4. 在设置页连续点击**版本号** 7 次启用开发者模式，进入 `Debug` 页查看探针、日志和构建信息。

命令的用途需要区分：

| 命令 | 用途 |
| --- | --- |
| `pnpm tauri dev` | 同时启动 Vite 和 Rust 原生应用，验证完整桌面流程 |
| `pnpm dev` | 仅前端浏览器开发，无原生 IPC，不能验证原生播放、登录、文件或系统集成 |
| `pnpm build` | 运行 `vue-tsc --build` 与 Vite，输出 `dist/` |
| `pnpm preview` | 预览构建后的前端，仍不包含原生后端 |
| `cargo check --manifest-path src-tauri/Cargo.toml --locked` | 检查 Rust，仍需平台依赖与 C++ 编译器 |

`pnpm tauri` 经过 `scripts/run-tauri.mjs`。开发端口默认 1420，被占用时在 1420–1469
中寻找可用端口，并同时更新 Vite 与 Tauri 地址。`NERI_DEV_PORT` 可指定端口，指定端口必须可用。
直接运行 `pnpm dev` 使用 Vite 严格端口配置，不自动顺延。

---

### 构建发布版 / Release Build

从仓库根目录运行：

```bash
pnpm tauri build -- --locked
```

该命令构建原生应用和安装包，**不会自动下载或打包 FFmpeg 共享库与推理运行库**。
构建 C++ 垫片只需要仓库头文件；实际 FFmpeg 解码依赖运行时的匹配共享库。
缺库时会尝试 Symphonia 回退，不能据此保证全部格式可播放。
缺推理运行库时，卡拉 OK 与自动对齐逐字歌词的入口不显示，其他功能照常。

分发完整功能的安装包时：

1. 按 [FFmpeg 构建说明](src-tauri/crates/neri-playback/native/ffmpeg/README.md)构建共享库，
   或从本仓库可信工作流取得匹配的 `ffmpeg-<目标>` artifact。
2. 将四个共享库、`LICENSE.txt` 与 `BUILDINFO.txt` 放入 `.cache/ffmpeg-build/<目标>/`。
   不混合不同架构或来源的库。
   推理运行库同样处理：`scripts/neural/build-runtime.sh` 构建，或取 `neural-<目标>` artifact，放入 `.cache/neural-build/<目标>/`。
3. 生成资源配置并传给 Tauri。Windows x64 示例：

   ```powershell
   node scripts/native/bundle-config.mjs windows-x86_64
   pnpm tauri build --config .cache/native-bundle/windows-x86_64.json -- --locked
   ```

配置生成器会核对 `BUILDINFO.txt` 与库文件哈希；只有其中一个组件时在目标后面写上 `ffmpeg` 或 `neural`。
`NERI_FFMPEG_DIR`、`NERI_NEURAL_DIR` 只控制运行时查找，不会把文件加入安装包。完整 Linux / macOS 命令见 FFmpeg 文档。

| 平台 | Rust 目标 | 动态库目标 | Release 产物 |
| --- | --- | --- | --- |
| Windows x64 | `x86_64-pc-windows-msvc` | `windows-x86_64` | NSIS `.exe` |
| macOS Apple Silicon | `aarch64-apple-darwin` | `macos-aarch64` | `.dmg`，最低系统配置 11.0 |
| macOS Intel | `x86_64-apple-darwin` | `macos-x86_64` | `.dmg`，最低系统配置 10.15 |
| Linux x64 | `x86_64-unknown-linux-gnu` | `linux-x86_64` | `.deb`、`.rpm`、`.AppImage.tar.gz` |

未指定 `--target` 时，默认产物目录是 `src-tauri/target/release/bundle/`；
显式目标使用 `src-tauri/target/<Rust目标>/release/bundle/`，`CARGO_TARGET_DIR` 可改变根目录。
Linux 本地生成 `.AppImage`，工作流上传时压为 `.tar.gz`。

Linux 产物会把 glibc 符号版本钉在构建机上：滚动发行版本机编出的包在 Debian / Ubuntu LTS 上会报
`GLIBC_2.xx not found`。Release 与 Artifacts 工作流在 `ubuntu:22.04` 容器里构建，下限固定为 glibc 2.35，
并用 `scripts/linux/check-glibc.sh` 校验主程序与随包动态库，用 `scripts/linux/check-appimage-tray.sh` 确认 AppImage 里的托盘库及其依赖都从包内加载。要把本地测试包发给别人时，用 Docker 或
Podman 运行 `scripts/linux/build-in-container.sh`，产物在 `src-tauri/target/linux-glibc-2.35/`，结束时会打印所需的最高 GLIBC 版本。

Flatpak 是可选渠道：`packaging/flatpak/` 把 `.deb` 重新打包进固定的 GNOME 51 运行时（WebKitGTK 版本随之固定），
本地构建步骤见清单开头的注释。Release 会额外运行 `flatpak.yml` 生成 `.flatpak` 工作流产物，失败不影响发布；
也可对已有 Release 手动运行该工作流。

macOS 使用 ad-hoc 签名，未经 Apple 公证。Release 检查 dylib 架构和签名，DMG 带 `-adhoc` 后缀。
基础 Tauri 配置的系统下限是 10.15；本地 arm64 发布构建应与 Release 一致设置
`MACOSX_DEPLOYMENT_TARGET=11.0` 并覆盖 `bundle.macOS.minimumSystemVersion`，
不能把基础值当成 arm64 支持承诺。

设置页在构建号 `<7位Git哈希>.<MMddHHmm>` 后用括号显示安装包版本，并提供构建 UUID 和时间戳。时间采用 UTC+8。
手动发布时，公开版本号和 MSI 内部版本号均为 `YY.M.月内分钟数`，每月 1 日 00:00 从 0 起算。例如，2026 年 11 月 21 日 13:40 对应 `26.11.29620`。
`scripts/run-tauri.mjs` 注入 `NERI_BUILD_EPOCH`，CI 统一 Git SHA、epoch 与 UUID，
用于关联多平台产物；不代表二进制逐字节可复现。`package.json` / Cargo 的 `1.0.0`
是打包元数据，与公开版本号无关。

---

### 项目结构与当前实现 / Project Layout

#### 前端与原生边界

- `src/main.ts`、`src/App.vue`、`src/views/`
  - 应用启动、路由和页面。桌面歌词与托盘弹窗由独立窗口入口挂载。
- `src/stores/`、`src/modules/`、`src/integrations/`
  - Pinia 状态与业务逻辑，覆盖播放、曲库、下载、歌词、设置、同步和一起听；`integrations/` 安装托盘、
    桌面歌词桥、剪贴板等宿主集成。
  - `modules/persistence/userData.ts` 在 store 创建前读取启动快照，并串行发送持久化写入。
- `src/components/`、`src/composables/`、`src/utils/`、`src/types/`
  - 播放器、AMLL 歌词、菜单、共用交互与工具函数；语言资源在 `src/i18n/`。
  - 分层只能向下依赖：`types → utils → modules → composables / stores / integrations → components → views`。
- `src-tauri/src/`（应用壳层 `neri-player-desktop`）
  - `main.rs`：组装根，只按顺序接起插件、托管状态、启动步骤、命令注册与运行期事件。
  - `lib.rs`、`state.rs`：模块入口与共享运行状态；`ipc_registry.rs` 是命令注册表与按窗口放行的 IPC 护栏，
    `playback_ticker.rs` 推送播放位置、同步媒体会话并检测曲终，`app_lifecycle.rs` 处理窗口与退出事件。
  - `commands/`：按业务划分的 IPC 入口（播放、账号、下载、本地文件、存储、同步、探索、诊断），
    较大的命令模块拆成子目录，例如 `player_cmd/`、`sync_cmd/`、`download_cmd/`、`discover/`。
  - `auth/cookies.rs`、`settings/`、`logging/`：凭据持久化、设置与统一日志。
  - `events.rs`、`platform_webview/`、`sync_state.rs`：为领域 crate 注入的宿主能力（事件、WebView 令牌、同步状态）。
- `src-tauri/crates/`（领域 crate，均不依赖 Tauri，依赖方向见 [实现概览](docs/implementation.md)）
  - `neri-playback`：CPAL 输出、Symphonia / FFmpeg 解码、Range / HLS、缓冲、队列、DSP、变速与媒体会话；
    `native/` 和共用仓库 `native/dsp` 的 C++17 代码由该 crate 的 `build.rs` 编译。
  - `neri-neural`：设备端推理（卡拉 OK 人声分离、歌词逐字对齐）、模型下载与缓存；算法的 C++ 在共用仓库 `native/`。
  - `neri-platform`：平台请求、授权、元数据与 Cookie Jar；不在前端复制平台签名或凭据逻辑。
  - `neri-library`：数据库、本地扫描与标签、歌单、歌词解析 / 匹配、统计、下载元数据与云同步。
  - `neri-listentogether`：一起听协议、会话与 WebSocket；前端部分在 `src/stores/listenTogether/`。
  - `neri-lanltw`：局域网一起听协议、房间状态机、传输与房间发现。
  - `neri-dnssd`：macOS 系统 DNS-SD（mDNSResponder）注册与浏览封装。
  - `neri-lyrics-api`：供其他软件读取当前歌词的本机只读接口。
  - `neri-mod`：模组的脚本引擎、隔离进程、安装包、权限核对与联网，与 Android 端同一套接口。
  - `neri-update`：应用内增量更新的清单、签名、补丁与替换文件。
  - `neri-common`、`neri-model`：错误、原子写入、凭据存储、配置备份编解码与共享数据模型。
- `scripts/`、`tools/quality/`、`.github/workflows/`
  - 前端回归、开发启动、FFmpeg 与推理运行库构建、跨端辅助检查、质量门禁与 CI / 发布。

新增 IPC 时，需要实现 `commands/` 入口（业务逻辑放进对应 crate）、在 `ipc_registry.rs` 的 `generate_handler!` 注册，
并同步前端命令、参数和返回类型；新的 `invoke()` 放在 stores / modules，不放进组件和页面。JavaScript 参数与 Rust / serde 命名保持一致。
共享状态复用已有 store / module，事件监听随组件或作用域销毁时清理。

#### 持久化边界

`neri-library` 的 `db/` 将歌单、收藏、历史、队列、统计、下载目录与同步元数据存入
`neri_user_data.db`，并维护 schema 和旧数据迁移。业务写入复用领域事务，
不为同一状态另建 JSON 副本；前端启动恢复与后续写入保持顺序。

本地音乐文件夹和曲目索引由 `neri-library` 的 `library/local_index.rs` 另存为 `local-library.json`。
它按文件大小和修改时间复用未变曲目，合并 notify 原生事件触发增量扫描，并在启动时更新。
文件夹管理、直接播放与导入歌单是独立操作；移除文件夹不应删除源文件或隐式改写歌单。

设置、凭据、缓存、音频和导出文件不全属于 SQLite。修改存储或清理流程前，
先确认实际目录和所有者，文件写入复用 `neri_common::fsutil` 等既有原子替换方式。

---

### 当前能力边界 / Current Boundaries

- **桌面应用与浏览器不同**：前端构建通过只证明类型检查和资源构建，
  不证明原生 IPC、WebView、登录窗口、音频设备或安装包可用。
- **平台能力受外部服务影响**：来源平台的授权、接口、地区和会员限制各不相同，
  不能将某一来源的成功推广到所有来源，也不能用 UI mock 代替真实请求验证。
- **解码依赖分发内容**：FFmpeg 配置测试、共享库实际解码和安装后运行是不同层次。
  开发缓存可加载库，不表示 Release 已包含库；macOS Intel 的 CI 解码覆盖也不同于其他目标。
- **同步范围是元数据**：本地路径不等于另一台设备可访问的媒体地址，云同步不替代音频备份，
  完整配置导出也不是数据库与媒体的完整备份。
- **V5 与旧客户端存在升级边界**：当前归档使用 V5，发布点仍为 `neriplayer-sync-v3.manifest`。
  远端低于 V5 时，用户确认每台设备都已更新之前不同步。
  保留旧格式读取、迁移确认和完整对象校验，不能仅凭文件名判断协议版本。
  修改 ProtoBuf、记录类型、删除或顺序语义时必须对照 Android 实现。
- **一起听跨仓库维护**：本仓库只能覆盖桌面客户端；Worker 和 Android 的变化需要单独核对。
  本地协议回归不代表已完成双端同房或真实网络验收。
- **凭据存储区分构建类型**：Release 使用应用侧加密文件，Debug 使用随机路径明文文件。
  该机制不承诺抵御同机同用户的恶意进程。完整配置导出可能包含授权和同步凭据，不能公开。

---

### 常见扩展路径 / Extension Paths

#### 1. 修改平台或搜索来源

应用本身不再接入新的平台，新的来源请写成模组。下面说的是已经接入的这些。

1. 先检查 `neri-platform` 的 `api/`、`auth/`，以及 `commands/discover/search_cmd.rs`、
   `commands/discover/explore_cmd.rs` 与 `commands/settings_cmd.rs` 中已有请求和取流入口。
2. 明确改的是搜索、元数据补全还是实际播放，保留原始曲目身份与最终播放来源的区别。
3. 同步前端来源模型、搜索状态、路由、登录、封面、歌词、下载和统计身份。
4. 添加解析 / 签名回归，并单独记录真实平台请求验证；不要提交账号凭据或签名 URL。
5. 自建服务器（`neri-platform` 的 `api/subsonic/`）的播放、下载和封面都经 `resource::get` 签名后发出，
   歌曲引用与封面指纹要与 Android 逐字节一致；界面代码在 `src/modules/server/`、`src/stores/server/` 与 `src/components/server/`。

#### 2. 修改播放、队列或音效

1. 从 `src/stores/player.ts`、`src/modules/playback/` 和
   `src-tauri/src/commands/player_cmd/` 追踪请求，再检查 `src-tauri/crates/neri-playback/`。
2. 同时检查取消、快速切歌、seek、预取、失败回退、续播与音频信息更新。
   保留 generation 校验和来源 / 客户端相关缓存身份。
3. DSP 变更还需检查 `src/modules/audioEffects/`、`neri-playback` 的 `processing/dsp.rs`、`processing/dsp_settings.rs`
   及 `vendor/NeriPlayer-Core/native/dsp` 的参数布局；不在实时音频回调中引入配置、锁等待或堆分配。
4. 逻辑测试外，在原生应用验证实际播放、输出设备切换和参数变化，记录系统与设备环境。

#### 3. 修改下载、本地音乐或标签

1. 查看 `src/modules/download/`、`src/stores/download.ts` 与
   `commands/download_cmd/`（`mod.rs`、`publish.rs`、`sidecars.rs`、`handover.rs`、`catalog.rs`、`recovery.rs`、
   `validation.rs`、`artwork.rs`、`resume.rs`、`parallel_range.rs`、`reservation.rs`、`extension.rs`），以及 `neri-library` 的 `download_metadata.rs`、`downloads.rs`。
2. 修改扫描和标签时检查 `commands/local_files_cmd.rs`，以及 `neri-library` 的 `library/local_index.rs`
   与 `library/local_file_tags.rs`，区分索引、歌单记录和真实文件。
3. 保留任务取消、恢复、sidecar 与清单一致性；使用测试文件验证失败 / 取消不会破坏原文件。
4. 涉及写标签时覆盖歌词、封面和 NP 元数据保留，并在写回后读回检查。

#### 4. 新增设置项

1. 在 `src/stores/settings.ts` 的 `AppSettings`、默认值与迁移规则中登记。
2. 同步 `src/views/SettingsView.vue`、`src/modules/settings/` 的搜索映射和 `src/i18n/` 翻译。
3. 后端行为复用已有 IPC 与 `src-tauri/src/settings/`，保持 `formatVersion` 和旧配置导入兼容。
4. 覆盖默认值、持久化、旧值迁移与重启后的行为；设置只在启动生效时明确提示。

#### 5. 修改歌词或桌面歌词

1. 查看 `src-tauri/crates/neri-library/src/lyrics/manager.rs`、`src/modules/lyrics/`、`src/stores/currentLyrics.ts`
   与 `src/components/LyricsView.vue`，区分解析、匹配和渲染职责。
2. 保留已匹配结果、翻译 / 罗马字、逐字结构、用户偏移和请求代次；不要假设来源格式相同。
3. 桌面歌词同时检查 `src/modules/desktopLyrics/`、`src/views/DesktopLyricsView.vue`
   与 `commands/desktop_lyrics_cmd.rs`，验证窗口锁定、点击穿透、拖动和关闭恢复。
4. 时间逻辑可用回归脚本验证；多窗口行为仍需在受影响桌面系统验证。

Bilibili CC 字幕移植依据 Android PR #575，参考提交 `43cf89ae2e331f80eecdb55efabc7c8f5d6df533`。
`biliSubtitle.ts` 负责解析、语言选择与字幕显示区间匹配；`biliSubtitleLoader.ts` 管理登录会话内缓存。
原生接口复用播放分 P 解析与 WBI 签名，字幕文件请求限定官方 CDN 并禁止重定向。
运行 `pnpm test:bili-subtitles`、`pnpm test:bili-subtitle-current` 和 `pnpm test:bili-subtitle-settings`。
固定字幕测试使用构造时间戳；真实登录、视频字幕与桌面窗口显示仍需原生环境验证。

#### 6. 修改 GitHub / WebDAV 同步

1. 先读 `neri-model` 的 `sync/models.rs`、`sync/proto_models.rs`，`neri-library` 的 `sync/serializer.rs`、
   `sync/archive/`、`sync/merge/`、`sync/manager.rs`，以及 `commands/sync_cmd/`，记录对照的 Android 提交。
2. 保持 ProtoBuf 字段号与 V4/V5 共用的记录类型；新字段需要缺省读取，旧字段号不能重新分配。
   保留三路合并、因果 token、删除记录和成员恢复语义。
3. Bilibili 分 P 跳过规则按 `bvid + cid` 绑定，使用 `biliVideoSkipRules` 和记录类型 14；
   清空时保留 tombstone，避免旧端恢复规则。
4. 迁移授权必须与当前后端、目标、凭据和远端内容匹配。GitHub 发布保留 HEAD 条件更新；
   WebDAV 同时维护有限排他集合租约和无锁兼容路径，保留适用的 ETag 条件写入、
   清单指纹检查、发布后回读及完整对象校验。旧单文件可在有租约或无租约时迁移；
   无租约迁移的每个对象和新清单均使用 `If-None-Match: *` 只创建不覆盖，
   发布前还会重读旧源并核对升级确认指纹。不要跳过这些并发与迁移保护。
   V4 只读，写入代码 `sync/archive/v4.rs` 仅供测试生成旧归档；V5 里的旧歌词来源发布后不再改写，重新发布时逐字节沿用；
   记录以补丁相对远端基线发布，两端对同一条记录的编码必须逐字节相同，否则没有改动的数据也会重新上传。
5. 执行桌面写 → Android 读 → Android 写 → 桌面读，覆盖编辑、删除、恢复与冲突。
   固定夹具的编解码测试不能替代 provider 和双端运行验收。

#### 7. 修改一起听

1. 同时检查 `src/stores/listenTogether/`、`src-tauri/crates/neri-listentogether/`
   与 `commands/listen_together_cmd.rs`，再对照 Android 客户端和 Worker。
2. 保持字段、角色权限、房间版本和旧协议回退；增量队列使用 `baseRoomVersion`，
   重复曲目以 `stableKey + occurrence` 定位。
3. 分享链接遵守设置和平台过滤，保留重连、看门狗与候选资源处理。
4. 自动回归外，验证桌面与 Android 同房、加入退出、重连、切歌、seek 和队列冲突。

#### 8. 修改窗口、快捷键或系统集成

1. 从 `src/main.ts`、`src/components/TitleBar.vue`、`src/modules/shortcuts/`、
   `src/integrations/tray.ts` 及对应 Rust 命令 / `main.rs`、`app_lifecycle.rs` 追踪生命周期。
2. 保留单实例、窗口状态、事件清理、IME 输入与全局快捷键边界；不要扩大不必要的 Tauri 权限。
3. 在实际 WebView 环境检查主窗口、托盘弹窗、桌面歌词、媒体键和退出路径。
   涉及平台分支时，明确记录已验证平台与未验证平台。

#### 9. 修改模组系统

1. 同一个模组两边都要能跑。运行库脚本只有一份，在 `vendor/NeriPlayer-Core/mod`，
   新接口先在共用仓库定下来，再移动子模块。
2. 新增一个请求要在 `neri-mod` 的 `broker/table.rs` 写明权限和次数，再在前端用 `registerModOperations` 登记执行的函数。
   电脑上做不到的能力加进运行库启动时给的缺席名单，让 `neri.has()` 如实回答，不要让它报错。
3. 隔离进程发来的内容、模组返回的列表和地址都当作不可信输入，数量和长度都要有上限；模组的文字只当纯文字显示。
4. 没有装模组的人不能因此变慢：播放、切歌和列表里的接入点先判断有没有模组订阅。
5. 跑 `cargo test -p neri-mod` 和 `cargo test --test mod_sandbox`，后者用真的可执行文件启动隔离进程。

---

### 调试与日志 / Debugging & Logs

- 设置页连续点击版本号 7 次启用开发者模式，`Debug` 页提供平台探针、最近日志、
  崩溃报告与诊断信息；入口见 `src/views/DebugView.vue` 和 `commands/debug_cmd.rs`。
- 前端 `src/utils/logger.ts` 与 Rust `log` 统一进入 `src-tauri/src/logging/`。
  最近日志保存在有界内存缓冲中，不依赖文件日志开关。
- 文件日志位于系统数据目录下的 `NeriPlayer/logs/`，崩溃报告在其 `crashes/` 子目录。
  文件日志开关需要重启生效，日志级别可即时调整。
- 排查 FFmpeg 关注 `audio-decoder` 日志，检查库目录、架构、版本、依赖和签名。
  加载结果在进程内缓存，替换库或调整目录后重启应用 / 测试进程。
- 报告问题时附系统 / 架构、构建版本 / UUID、复现步骤、音源和实际结果。
  分享前人工检查脱敏结果，删除 Cookie、Token、私有路径与签名链接等敏感内容。

#### Linux WebKitGTK / NVIDIA

`src-tauri/src/linux_graphics.rs` 在 GTK / WebKit 初始化前检测已经加载的 NVIDIA 私有驱动，
通过 `/proc` 或 `/sys` 判断，不将仅存在 NVIDIA 硬件或 nouveau 等同于私有驱动。
检测到后，默认禁用 NVIDIA explicit sync、将驱动在途帧上限设为 1、关闭 DMA-BUF atlas，
并使用 SHM 共享内存合成。这里的在途帧上限不是帧率承诺，也不等于关闭整个 DMA-BUF renderer。
前端会将整页路由切换、播放页滑动和遮罩动画降为即时切换，减少大图层重绘。

与显卡无关，`src-tauri/src/linux_webkit_compositor.rs` 在 WebKitGTK 2.54.x 上默认设置
`WEBKIT_USE_SKIA_FOR_COMPOSITION=0`，退回 TextureMapper 合成器，规避 2.54 Skia 合成器引起的
过渡与动态背景闪烁（上游 WebKit bug 327524 / 326841，修复未回合到 2.54.x），仍保留 GPU 加速。
显式设置该变量（如 `=1`）或设置 `NERI_WEBKIT_KEEP_SKIA_COMPOSITOR=1` 可保留 Skia；实际版本与决定记录在 `linux-graphics` 日志中。

Debian / Ubuntu 打包的 WebKitGTK（含 AppImage 内置的 Ubuntu 22.04 版）带有
`disable-nvidia-dmabuf.patch`，在 NVIDIA 上不启用 DMA-BUF renderer。2.50 起这是唯一的加速合成路径，
`webkit://gpu` 会显示 `Policy: never`，整页由 CPU 绘制，滚动与歌词页明显卡顿。兼容层因此默认设置
`WEBKIT_FORCE_DMABUF_RENDERER=1`；未打补丁的 WebKit 不读取该变量。另外 nvidia-drm 不支持
`drmWaitVBlank`，WebKit 会退回 60Hz 定时器，NVIDIA 驱动的显示器上 WebView 最高 60fps。

「设置 → 性能与诊断 → 高刷新率」（`src-tauri/src/linux_high_refresh.rs`，默认关闭，重启生效）解除这个上限：
驱动不支持时由可执行文件导出的 `drmWaitVBlank` 按 CRTC 刷新周期模拟 vblank，在页面加载前关闭 WebKit 的
`PreferPageRenderingUpdatesNear60FPS`，并给 GTK3 帧时钟补上显示器的刷新间隔。开启时若未显式设置
`WEBKIT_FORCE_VBLANK_TIMER`，会把它设为 `0`，兼容层不再强制定时 vblank。开关存为配置目录下的空文件
`linux-high-refresh-rate`（如 `~/.config/moe.ouom.neriplayer.desktop/`），进不了界面时删掉它即可关闭；
是否生效看 `webview` 日志里的 `PreferPageRenderingUpdatesNear60FPS disabled` 与 `emulating vblank`。

已经显式设置的 NVIDIA / WebKit 环境变量优先，兼容层不覆盖它们。
例如显式设置 `WEBKIT_DISABLE_DMABUF_RENDERER` 时，不再叠加强制 SHM。
可按问题逐项对照以下开关，修改后以新进程验证：

| 环境变量 | 作用 |
| --- | --- |
| `NERI_DISABLE_NVIDIA_QUIRK=1` | 跳过整个兼容层，也不启用由该状态触发的前端转场降级 |
| `NERI_WEBKIT_KEEP_DMABUF=1` | 不强制 SHM，保留 DMA-BUF 硬件合成；atlas 仍按独立规则处理 |
| `NERI_WEBKIT_KEEP_DMABUF_ATLAS=1` | 不自动关闭 DMA-BUF atlas，不改变 SHM 的独立选择 |
| `NERI_NVIDIA_FRAMES_ALLOWED=N` | 覆盖默认在途帧上限 1；`0` 表示不设置该上限 |
| `NERI_NVIDIA_NO_VSYNC=1` | 显式关闭垂直同步，可能出现撕裂，默认不启用 |
| `NERI_WEBKIT_DMABUF_NO_GBM=1` | 请求绕过 NVIDIA GBM 分配路径，默认不启用 |
| `NERI_WEBKIT_FORCE_VBLANK_TIMER=1` | 请求使用定时 vblank，默认不启用 |
| `NERI_WEBKIT_SOFTWARE_COMPOSITING=1` | 关闭加速合成，作为排障兜底，可能明显降低性能 |
| `NERI_WEBKIT_NO_FORCE_DMABUF=1` | 不设置 `WEBKIT_FORCE_DMABUF_RENDERER`，打补丁的 WebKit 会在 NVIDIA 上退回 CPU 绘制，仅用于排障 |

在 Linux shell 中仅对本次开发启动设置变量，例如：

```bash
NERI_WEBKIT_KEEP_DMABUF=1 pnpm tauri dev
```

不需要为排障全局修改系统配置。记录驱动、桌面会话、WebKitGTK 版本、实际环境变量和
`linux-graphics` 日志；这些兼容策略不能替代目标系统上的实际界面验证。

`src-tauri/src/startup/webkit_watch.rs` 监听主窗口与桌面歌词窗口的 `web-process-terminated`：web 进程崩溃或超出内存上限时，
按 `startup/webview_failure.rs` 与 Windows 共用的规则就地重新加载（每个窗口 10 分钟内最多 3 次），主窗口的页面没了时先暂停播放，
重新加载后的界面与引擎状态一致；次数用完则等用户从托盘或启动器再次打开窗口时重新加载，不再留下无法恢复的空白窗口。
处理结果记录在 `webview` 日志中。

---

### 测试与提交流程 / Testing & PR

1. 阅读相关源码、文档和现有测试，检查 `git status`，保留已有未提交修改。
2. 保持修改范围聚焦，为行为修复增加能复现问题的回归。
3. 先执行针对性检查，再按影响范围运行类型检查、Rust 检查、原生验收和必要的打包。
4. 检查完整 diff，不引入可修复 warning，不提交构建产物、凭据、私有数据或无关依赖升级。
5. 严格填写 [PR 模板](.github/PULL_REQUEST_TEMPLATE.md)，记录实际命令、结果、未验证内容及原因；
   UI 变化附截图或录屏。Commit 与 PR 标题使用英文 Conventional Commits，
   例如 `fix(player): preserve track identity during fallback`。

常用检查入口：

```bash
pnpm typecheck
pnpm lint
pnpm test
pnpm build
python3 -B tools/quality/module_boundaries.py
python3 -B tools/quality/ipc_contract.py
pnpm crap
cargo fmt --manifest-path src-tauri/Cargo.toml --all --check
cargo clippy --manifest-path src-tauri/Cargo.toml --locked --workspace --all-targets -- -D warnings
cargo clippy --manifest-path src-tauri/Cargo.toml --locked --workspace --all-targets --release -- -D warnings
cargo test --manifest-path src-tauri/Cargo.toml --locked --workspace
```

`pnpm test` 先通过 `scripts/test-frontend.mjs` 枚举并按处理器数并行运行 `package.json` 的全部 `test:*`，再运行 Vitest 单测（`src/**/__tests__/*.test.ts`，单独运行用 `pnpm unit`，覆盖率用 `pnpm unit:coverage`）。
这些脚本覆盖纯逻辑、store、组件 / IPC mock 与源码约束，不是浏览器端到端测试。
其中 `test:config-backup-codec` 使用项目固定 Rust 工具链运行实际配置编解码器与 Node 加密互通检查，
因此 `pnpm test` 也需要 Rust。测试工作目录位于被忽略的 `docs/tmp/`，结束后自动清理。
新增回归在 `package.json` 注册并沿用相邻测试模式。针对性入口示例：

| 变更领域 | 示例命令 |
| --- | --- |
| 播放、队列与续播 | `pnpm test:playback-request`、`pnpm test:playback-queue`、`pnpm test:long-form-progress` |
| 下载、本地扫描与持久化 | `pnpm test:download-cancellation`、`pnpm test:local-scan-store`、`pnpm test:user-data-persistence` |
| 歌词与桌面歌词 | `pnpm test:lyrics-request`、`pnpm test:lyric-offset-store`、`pnpm test:desktop-lyrics` |
| 音效 | `pnpm test:audio-effects-model`、`pnpm test:audio-effects-store`、`pnpm test:audio-effects-ui` |
| 同步与分 P 规则 | `pnpm test:sync-protocol-upgrade`、`pnpm test:history-sync`、`pnpm test:bili-video-skip` |
| 一起听 | `pnpm test:listen-together-protocol`、`pnpm test:listen-together-queue`、`pnpm test:listen-together-reconnect` |
| 原生界面与打包配置 | `pnpm test:tray-popup`、`pnpm test:title-bar-window-state`、`pnpm test:native-bundle` |

完整清单以 `package.json` 为准。Rust 可以按 crate 和模块过滤：

```bash
cargo test --manifest-path src-tauri/Cargo.toml --locked -p neri-library --lib sync::
cargo test --manifest-path src-tauri/Cargo.toml --locked -p neri-listentogether
cargo test --manifest-path src-tauri/Cargo.toml --locked -p neri-library --lib library::local_file_tags::tests
```

动态库打包配置测试使用模拟库；实际解码测试还需匹配共享库。
未设置 `NERI_REQUIRE_FFMPEG=1` 时，部分测试缺库会跳过。
按 [FFmpeg 文档](src-tauri/crates/neri-playback/native/ffmpeg/README.md)设置 `NERI_FFMPEG_DIR` 和该变量后运行解码测试，
再单独验证安装包内资源与安装后播放。

Android JVM 反向解码辅助检查：

```powershell
./scripts/test-sync-android-interop.ps1 -AndroidRoot <Android仓库路径> -ExportFixtures
```

脚本需要 PowerShell 7、Python、Java、Android 源码及指定版本的已有 Kotlin /
kotlinx.serialization Gradle 缓存。它还直接调用 `node:zlib` 的 `zstdDecompressSync`，
因此需要支持该 API 的 Node，例如 22 系列的 22.15.0 或更新版本；主项目 CI 使用的 Node 20
不能运行此辅助步骤。该 API 的加入版本见 [Node 官方文档](https://nodejs.org/download/release/v22.16.0/docs/api/zlib.html#zlibzstddecompresssyncbuffer-options)。
可用 `-NodePath` 指定对应的 Node 可执行文件；先用同一可执行文件自检，结果应为 `function`：

```powershell
node -p "typeof require('node:zlib').zstdDecompressSync"
```

脚本只读取 Android 源码与缓存、保留审计产物，
不安装缺失依赖、不访问云端，也不替代 Android 整仓 Gradle、provider 或设备互通测试。
跨端验收优先使用模拟器；操作真实手机或其他实体设备前需要获得明确授权。

当前工作流边界：

- **CI / `build.yml`**：main / master 推送、PR 或手动触发，运行前端类型检查、ESLint、回归脚本与 Vitest
  （含覆盖率摘要）和构建；质量门禁（模块边界、IPC 契约及其自测）；Linux 上的 rustfmt 与 debug / release
  Clippy、完整 workspace 测试与 Rust 覆盖率（`cargo llvm-cov`）；四目标 Rust locked check 与部分测试；
  以及 Windows x64、macOS arm64、Linux x64 上随包 FFmpeg 的解码检查和推理运行库的真模型检查。
- **Artifacts / `artifacts.yml`**：main / master 推送或手动触发，生成四目标测试包；
  安装包保留 3 天、构建元数据保留 14 天，不发布 GitHub Release。
- **启动冒烟测试 / `scripts/smoke/`**：Artifacts 和 Release 都会把刚打好的安装包装上并启动一次，
  等到界面就绪、保持运行、第二次启动交给已有窗口且没有崩溃报告才算通过。脚本只在 CI 里运行，不会动本机安装的应用。
- **FFmpeg / `ffmpeg.yml`**：手动或被其他工作流调用，生成四份 `ffmpeg-<目标>` artifact。
- **Neural runtime / `neural.yml`**：同上，生成四份 `neural-<目标>` artifact。
- **Release / `release.yml`**：`v*` 标签或手动指定 `target_ref`，独立构建并检查安装包。
  手动路径生成构建版本标签；标签触发且标签含连字符时标记 prerelease。
  Release 附 FFmpeg 源码、构建脚本、macOS 安装说明与 `SHA256SUMS.txt`。

门禁规则与基线说明见 [tools/quality/README.md](tools/quality/README.md)，可维护性度量可用 `python3 -B tools/quality/maintainability.py --run` 复现。
CI 和 Artifacts 对纯文档、许可证和模板变更设有路径忽略；没有运行记录不等于检查通过。
冒烟测试只证明安装包能启动，不替代安装后的原生验收。

---

### 法律与许可 / Legal & License

- 本项目仅供学习与研究，请遵守适用法律与来源平台规则；项目及维护者不接受任何形式的
  赞助、捐赠或商业资助。
- 当前项目与贡献使用 **GPL-3.0-or-later**，见 [LICENSE](LICENSE)。
  2026-10-07 之前按 MIT 发布的代码保留 [原声明](LICENSES/MIT.txt)。
- `vendor/applemusic-like-lyrics` 按自身 AGPL-3.0 许可分发。
  FFmpeg 共享库未启用 GPL / nonfree 组件，按 LGPL-2.1-or-later 分发，
  需要保留许可、构建信息、对应源码和构建脚本。
- `vendor/NeriPlayer-Core` 按 GPL-3.0 分发，不采用 Android USB 路径的替代授权。
- 移植 Android 或其他项目实现时，保留版权和许可声明，在提交正文注明来源及对照版本。
  不提交或公开 Cookie、Token、密码、完整配置导出、私有曲库、数据库或敏感日志。

---

### 沟通方式 / Communication

缺陷报告与功能建议请使用 [Issues](https://github.com/cwuom/NeriPlayer-Desktop/issues)，
提供可复现步骤、构建信息和已脱敏证据，并遵守 [社区行为准则](CODE_OF_CONDUCT.md)。
涉及平台接入、同步模型、一起听协议或大幅架构调整，建议先通过 Issue 对齐范围与兼容性要求。


