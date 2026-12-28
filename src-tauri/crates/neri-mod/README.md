[English](#english) | [中文](#中文)

# neri-mod

## 中文

NeriPlayer 桌面端的模组系统。与 Android 端使用同一套接口和同一份运行库脚本（`assets/`），手机上的 `.js` 和 ZIP 模组可以直接装。
给作者看的文档只有一份，在 Android 仓库的 [docs/mod](https://github.com/cwuom/NeriPlayer/tree/master/docs/mod)；
桌面端和手机不一样的地方写在[使用手册](../../../docs/user-guide.md#模组)里。

| 模块 | 职责 |
| --- | --- |
| `engine`、`heap`、`isolate`、`transforms` | 在 QuickJS 上执行一个模组：时间和内存上限、定时器、编码与加解密 |
| `sandbox` | 脚本所在的单独进程、与它之间的管道，以及进程自己放弃的系统能力 |
| `runtime` | 会话按需启动、闲置后关闭；没有会话时进程也结束 |
| `manifest`、`pack` | 读清单、权限、接入点和语言文件；读写 ZIP |
| `broker` | 一个请求能不能做：权限、次数、用户在不在场、要不要问 |
| `net` | 模组唯一的联网出口：域名范围、本机与局域网地址、重定向、大小上限 |
| `store` | 装着的模组、它们的设置和私有数据 |
| `manager` | 对外的门面 `Mods`：安装、授权、登录、定时任务、日志，以及应用叫模组做事 |

### 宿主要提供的

| 接口 | 用途 |
| --- | --- |
| `ModHost` | 执行核对过的请求（播放器、歌单、界面），以及在模组变化时得到通知 |
| `Vault` | 保存账号会话。会话只交给登录它的那个模组 |
| `HttpClients` | 带代理和 DNS 设置的 HTTP 客户端；连接前用 `refuse_local` 核对解析出来的地址 |
| `run_sandbox` | 可执行文件带 `SANDBOX_ARGUMENT` 启动时，`main` 的第一件事就是调用它 |

### 接口上和手机不一样的地方

`manager/boot.rs` 的 `ABSENT` 列出电脑上没有的能力，`neri.has()` 照着它回答：震动、手势、`audio.effects` 的全部环节、`audio.listen`、`server` 和 `power.changed`。其余的差别：

| 接口 | 电脑上 |
| --- | --- |
| `ui.share` | 放进剪贴板 |
| `ui.show` | 封面、歌词和队列都是打开播放页 |
| `network.changed` | 只分 `wifi` 和 `offline` |
| `output.changed`、`notification.text` 的 `output` | 按输出设备的名字猜，猜不出来是 `other` |
| `audio.analysis` | 没有高潮的位置，`climaxes` 总是空的 |
| `server.push`、`server.address` | 不报错，回答没有人在听、端口没有开 |
| 着色器的 `spectrum`、`waveform` | 实际播放输出：64 个按对数排列的频带（从左到右由低到高），128 个波形采样。宿主 float `spectrumLive` 为 1 表示支持原生纹理，而非当前非静音。不开放脚本 `audio.listen`。 |
| `playback.resolve` 和音源给的 m3u8 地址 | 放不了，提示用户 |
| `platform.create`、从普通的平台歌单里 `remove`、写 Bilibili 和 YouTube、`collections` 的 `artists` | 报错并写明原因 |

### 约束

- 权限只在 `broker` 里判断。新增一个请求要写进 `broker/table.rs`，没写的一律当作不认识。
- 隔离进程按已经失守来对待：它发来的每一项都在这一侧重新核对。
- 来回的内容是原样传递的 JSON 文字，不解析再重写，键的先后不会变；不要打开 `serde_json` 的 `preserve_order`。
- 运行库脚本、自带模组和示例与手机端共用，在子模块 [`vendor/NeriPlayer-Core/mod`](https://github.com/cwuom/NeriPlayer-Core/tree/main/mod)，要改先到那边改。测试会把示例全部跑一遍。
- 没有装模组或者没有模组在用时，不持有进程、线程和连接。

```bash
cargo test -p neri-mod
# 再用手头的模组试一遍：目录里放 .js 和 .zip
NERI_MOD_SAMPLES=/path/to/mods cargo test -p neri-mod local_samples_run -- --nocapture
```

## English

The mod system of NeriPlayer Desktop. It uses the same interface and the same runtime scripts (`assets/`) as the Android app, so `.js` and ZIP mods made for the phone install unchanged.
There is one set of docs for authors, in the Android repository under [docs/mod](https://github.com/cwuom/NeriPlayer/tree/master/docs/mod);
what differs on a computer is described in the [user guide](../../../docs/user-guide_EN.md#mods).

| Module | Responsibility |
| --- | --- |
| `engine`, `heap`, `isolate`, `transforms` | Running one mod on QuickJS: time and memory limits, timers, encodings and ciphers |
| `sandbox` | The separate process scripts run in, the pipe to it, and the system abilities that process gives up |
| `runtime` | Sessions start on demand and close when idle; with no session left the process ends too |
| `manifest`, `pack` | Reading the manifest, permissions, contributions, and language files; reading and writing ZIP |
| `broker` | Whether a request may go ahead: permission, budget, whether the user is present, whether to ask |
| `net` | The only way out to the network: host rules, local addresses, redirects, size limits |
| `store` | Installed mods with their settings and private data |
| `manager` | The `Mods` facade: installing, granting, signing in, scheduled tasks, logs, and calls into mods |

### What the host provides

| Interface | Purpose |
| --- | --- |
| `ModHost` | Carries out checked requests (player, playlists, interface) and hears when mods change |
| `Vault` | Stores account sessions. A session is only ever given to the mod that signed in |
| `HttpClients` | HTTP clients with the proxy and DNS settings applied; resolved addresses are checked with `refuse_local` before connecting |
| `run_sandbox` | Must be the first thing `main` calls when the executable is started with `SANDBOX_ARGUMENT` |

### Where the interface differs from the phone

`ABSENT` in `manager/boot.rs` lists the abilities a computer lacks, and `neri.has()` answers from it: vibration, gestures, every node of `audio.effects`, `audio.listen`, `server`, and `power.changed`. The other differences:

| Interface | On a computer |
| --- | --- |
| `ui.share` | Goes to the clipboard |
| `ui.show` | Cover, lyrics, and queue all open the player page |
| `network.changed` | Only `wifi` and `offline` |
| `output.changed`, and `output` in `notification.text` | Guessed from the name of the output device, `other` when unsure |
| `audio.analysis` | No climax positions, `climaxes` is always empty |
| `server.push`, `server.address` | Do not fail; they answer that nobody listens and no port is open |
| `spectrum` and `waveform` in shaders | Actual player output: 64 logarithmic frequency bands (low to high from left to right) and 128 waveform points. Host float `spectrumLive` = 1 identifies native texture support, not whether sound is playing. No script-level `audio.listen`. |
| m3u8 addresses from `playback.resolve` or a source | Cannot be played, and the user is told |
| `platform.create`, `remove` on ordinary platform playlists, any write to Bilibili or YouTube, `artists` in `collections` | Fail with a message that says why |

### Constraints

- Permissions are decided in `broker` only. A new request goes into `broker/table.rs`; anything missing there is unknown.
- The sandbox process is treated as already compromised: everything it sends is checked again on this side.
- Values cross as unmodified JSON text and are never parsed and rewritten, so key order survives. Do not enable `preserve_order` in `serde_json`.
- The runtime scripts, bundled mods and examples are shared with the phone app in the submodule [`vendor/NeriPlayer-Core/mod`](https://github.com/cwuom/NeriPlayer-Core/tree/main/mod); changes start there. The tests run every example.
- With no mod installed or in use, no process, thread, or connection is held.

```bash
cargo test -p neri-mod
# Try the mods you have at hand: a directory with .js and .zip files
NERI_MOD_SAMPLES=/path/to/mods cargo test -p neri-mod local_samples_run -- --nocapture
```
