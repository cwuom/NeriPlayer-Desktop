[English](#english) | [中文](#中文)

# neri-lyrics-api

## 中文

供桌面歌词、任务栏歌词等其他软件读取当前歌曲、播放进度和歌词的本机接口，兼容 SPW Lyrics 的 Local Lyrics API v1。默认关闭；只绑 `127.0.0.1`、只读，每个请求都要带访问令牌。接入说明见 [`docs/local-lyrics-api.md`](../../../docs/local-lyrics-api.md)。

| 模块 | 职责 |
| --- | --- |
| `hub` | 当前曲目、进度与歌词的最新状态，判断哪些变化需要通知 |
| `protocol` | 对外的 JSON 结构 |
| `request` | 读取请求头，校验地址、方法、令牌与路径 |
| `server` | 一次性快照与 SSE 推送，连接数、写入时间上限 |
| `service` | 按设置启停，向界面报告端口占用等问题 |

这里不知道 Tauri，也不读设置和凭据：播放进度由应用的播放心跳喂入，歌词由界面推来，端口与令牌由应用壳层给出。

```bash
cargo test -p neri-lyrics-api
```

## English

A local interface that lets other software, such as desktop or taskbar lyrics, read the current song, playback position, and lyrics. It is compatible with the SPW Lyrics Local Lyrics API v1. Off by default, bound to `127.0.0.1` only, read-only, and every request needs an access token. See [`docs/local-lyrics-api_EN.md`](../../../docs/local-lyrics-api_EN.md) for integration.

| Module | Responsibility |
| --- | --- |
| `hub` | Latest track, position, and lyrics; decides which changes are announced |
| `protocol` | The JSON structures on the wire |
| `request` | Reads request headers; checks address, method, token, and path |
| `server` | One-shot snapshots and SSE, with connection and write-time limits |
| `service` | Starts and stops with the settings; reports problems such as a taken port |

The crate knows nothing about Tauri, settings, or stored credentials: the app's playback ticker feeds the position, the page pushes the lyrics, and the app shell supplies the port and token.

```bash
cargo test -p neri-lyrics-api
```
