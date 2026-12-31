[English](#english) | [中文](#中文)

# neri-platform

## 中文

在线平台的协议层：请求、签名/加密、响应解析与登录态模型。依赖 `neri-common` 与 `neri-model`，不依赖 Tauri。

| 模块 | 职责 |
| --- | --- |
| `api::netease` | 网易云客户端、weapi/eapi/linuxapi 加密与听歌打卡的 NCBL 加密日志 |
| `api::qq` | QQ 音乐搜索、歌词与取流 |
| `api::bilibili` | B 站客户端（WBI 签名、合集/分 P、字幕） |
| `api::youtube` | YouTube Music：InnerTube 目录、取流客户端选择、`player.js` 的 sig/n 求解（受限 QuickJS） |
| `api::lrclib` | LRCLIB 歌词 |
| `api::kugou` | 酷狗歌曲搜索，只给洛雪音源找歌用 |
| `api::mod_media` | 应用替模组取歌曲文件和封面，按该模组的权限和域名逐跳核对 |
| `api::subsonic` | Navidrome 等 Subsonic / OpenSubsonic 服务器：账号、目录、歌词、播放记录，以及占位地址与签名地址的换算 |
| `api::network` | 网络路由：自定义 HTTP/SOCKS5 代理与 DNS over HTTPS（按主机缓存 60 秒），宿主安装后各客户端经 `configure` 套用 |
| `api::transport` | 代理兜底通道（按平台记住走通的路由，HTTP/2 流被重置时改用 HTTP/1.1 重发）与带大小上限的 JSON 响应解析 |
| `auth::state` | 各平台登录态与 Cookie 条目 |
| `auth::cookie_jar` | reqwest Cookie Jar 的注入、回读、过期与白名单解析（持久化在宿主） |
| `auth::coordination` | 登录/登出操作的并发协调 |

宿主注入：YouTube 取流需要的「是否绕过系统代理」和隐藏 WebView 里的 PoToken 铸造通过 `api::youtube::host::YouTubeHost` 注入；桌面端实现在 `src-tauri/src/platform_webview/`。网易云评论令牌同样依赖 WebView，整体放在宿主。

约束：

- 签名与加密方案必须与平台现有实现逐字节一致，改动前先对照 Android 端。
- `api::subsonic` 的签名只在发请求时补上，返回给上层的模型、错误和日志里不能出现签名地址、token 或密码。
- `api::youtube::challenge` 用的求解脚本与手机端共用，在 `vendor/NeriPlayer-Core/youtube`。它在 QuickJS 里执行远端脚本，不要向脚本暴露网络、文件或 IPC 能力。

```bash
cargo test -p neri-platform
```

## English

Protocol layer for online platforms: requests, signing/encryption, response parsing, and login state models. Depends on `neri-common` and `neri-model`, not on Tauri.

| Module | Responsibility |
| --- | --- |
| `api::netease` | NetEase client, weapi/eapi/linuxapi encryption, and NCBL-encrypted listening logs for scrobbling |
| `api::qq` | QQ Music search, lyrics, and stream URLs |
| `api::bilibili` | Bilibili client (WBI signing, collections/parts, subtitles) |
| `api::youtube` | YouTube Music: InnerTube catalog, playback client selection, sig/n solving for `player.js` in a restricted QuickJS |
| `api::lrclib` | LRCLIB lyrics |
| `api::kugou` | Kugou song search, used only to find songs for LX Music sources |
| `api::mod_media` | Fetches song files and covers for mods, checking every hop against the permissions and hosts of that mod |
| `api::subsonic` | Navidrome and other Subsonic / OpenSubsonic servers: accounts, catalog, lyrics, play reporting, and turning placeholder addresses into signed ones |
| `api::network` | Network route: custom HTTP/SOCKS5 proxy and DNS over HTTPS (answers cached per host for 60 seconds); the host installs it and every client applies it through `configure` |
| `api::transport` | Proxy fallback transport (remembers the working route per platform, resends over HTTP/1.1 when an HTTP/2 stream is reset) and size-capped JSON response parsing |
| `auth::state` | Per-platform login state and cookie entries |
| `auth::cookie_jar` | Injecting, reading back, expiring, and allow-list parsing of cookies in the reqwest jar (persistence lives in the host) |
| `auth::coordination` | Concurrency coordination of login/logout operations |

Host injection: YouTube playback needs "bypass the system proxy" and PoToken minting in a hidden WebView; both come through `api::youtube::host::YouTubeHost`, implemented in `src-tauri/src/platform_webview/`. The NetEase comment token also needs a WebView and lives entirely in the host.

Constraints:

- Signing and encryption must match the platforms byte for byte; compare with the Android client before changing them.
- `api::subsonic` signs only when a request is sent; models, errors, and logs handed to other layers must never contain signed addresses, tokens, or passwords.
- The solver scripts of `api::youtube::challenge` are shared with the phone app and live in `vendor/NeriPlayer-Core/youtube`. It runs remote scripts in QuickJS; never expose network, file, or IPC capabilities to them.

```bash
cargo test -p neri-platform
```
