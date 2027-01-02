[English](./local-lyrics-api_EN.md) | [中文](./local-lyrics-api.md)

# 本地歌词接口

桌面歌词、任务栏歌词、动态壁纸等软件可以通过这个只读接口，在本机读取 NeriPlayer 当前的歌曲、播放进度和歌词。

接口兼容 [SPW Lyrics 的 Local Lyrics API v1](https://github.com/GaBoron/SPW-Lyrics/blob/main/docs/local-lyrics-api.md)。已经支持这套协议的软件，把端口和令牌换成 NeriPlayer 的就能读；字段含义、进度推算和重连规则以那份文档为准，下面只写接入步骤和 NeriPlayer 的不同之处。

## 开启

1. 打开「设置 → 桌面歌词 → 允许其他软件读取歌词」，默认关闭。
2. 在展开的选项里复制接口地址和访问令牌，填到要读取歌词的软件里。
3. 端口默认 `47832`（SPW Lyrics 默认用 `47831`，两者可以同时开），可以改成 `1024`–`65535`。

令牌相当于密码，不要贴到问题反馈、截图或源代码里。点「更换令牌」后，还在用旧令牌的软件会立即断开。

## 读取

| 请求 | 返回 |
| --- | --- |
| `GET /v1/current` | 一次完整快照（JSON） |
| `GET /v1/events` | SSE：先发一份完整快照，之后只在有变化时推送 |

```bash
curl -N -H "Authorization: Bearer 你的令牌" http://127.0.0.1:47832/v1/events
```

`snapshot` 事件与 `/v1/current` 的内容相同，换歌、歌词或偏移变化时发送；`playback` 事件不带歌词，在播放、暂停、跳转、变速或进度误差达到 250 ms 时发送。平时不会连续推送进度，客户端要按 `positionMs`、`sampledAtMs` 和 `playbackRate` 自己推算：

```text
当前进度 = positionMs + (playing ? (现在 - sampledAtMs) * playbackRate : 0)
歌词时间 = 当前进度 - lyrics.offsetMs
```

快照示例：

```json
{
  "protocolVersion": 1,
  "sessionId": "5d29c8a4-4f2d-4d6e-9b7a-0b2f0e9c2c10",
  "revision": 12,
  "trackRevision": 3,
  "active": true,
  "identity": { "sessionId": "5d29c8a4-…", "trackRevision": 3, "trackKey": "c8f1…" },
  "track": {
    "title": "示例歌曲", "artist": "歌手 A / 歌手 B", "artists": ["歌手 A", "歌手 B"],
    "album": "示例专辑", "durationMs": 215000
  },
  "playback": {
    "state": "playing", "playing": true, "positionMs": 54320, "playbackRate": 1.0,
    "sampledAtMs": 1766566104000
  },
  "lyrics": {
    "available": true, "status": "ready", "updating": false,
    "origin": "host", "source": "netease", "sourceName": "NetEase Cloud Music",
    "format": "lrc", "ttml": "",
    "spl": "[00:01.000]<00:01.000>第<00:01.500>一句[00:03.000]\n[00:01.000]First line",
    "offsetMs": -1000, "trackOffsetMs": 0, "sourceOffsetMs": -1000
  },
  "emittedAtMs": 1766566104000
}
```

## NeriPlayer 的取值

- `track` 与系统媒体会话（Windows 媒体控件、macOS「播放中」、Linux MPRIS）用同一份信息，可以用歌名、歌手和时长把两边对上。切歌时媒体控件会立刻显示新歌，接口要等新歌加载好才换，加载期间报告的仍是上一首。
- `lyrics.spl` 是普通 LRC，逐字歌词带 `<时间>` 标记，字与字之间有停顿时，前一个字的后面会多一个结束标记；没有逐字时间、但唱完后有停顿的行（以及最后一行）会把整行写成一个字，用来给出结束时间；译文在原文的下一行，行首时间相同。正文里的尖括号换成了全角，不会和标记混淆。
- 不提供音译，`lyrics.ttml` 始终为空。
- `lyrics.offsetMs` 正值表示延后显示，与 NeriPlayer 界面里的偏移方向相反。`spl` 没有叠加偏移，只应用一次。
- `lyrics.status` 只会是 `ready`、`loading` 或 `unavailable`，超过 1 MiB 的歌词按 `unavailable` 报告；`playback.state` 只会是 `playing`、`paused` 或 `stopped`。
- `lyrics.source` 取值为 `netease`、`qq`、`kugou`、`lrclib`、`amll_ttml`、`bilibili_cc`、`youtube`、`subsonic`、`local`、`localedit`、`mod`，来源未知时为空。

## 安全

- 只监听 `127.0.0.1`，局域网里的其他设备连不上；`Host` 必须是 `127.0.0.1:<端口>`，写成 `localhost` 会返回 `403`。
- 每个请求都要带 `Authorization: Bearer <令牌>`。令牌不能放在网址里，带查询参数会返回 `400`。
- 只读：不能控制播放，也读不到文件路径、账号和播放地址。不返回 CORS 头，网页脚本读不到内容。
- 令牌和登录信息一样加密存放，不写进设置文件、日志和导出的配置。
- 同时最多 8 个 SSE 订阅、32 个连接；10 秒收不下数据的客户端会被断开。

## 常见问题

| 现象 | 先检查 |
| --- | --- |
| 连接被拒绝 | 设置里是否显示接口地址；提示端口被占用时换一个端口 |
| `401` | 重新复制令牌；更换过令牌后其他软件也要重新填写 |
| `403` | 地址要用 `127.0.0.1`，不能用 `localhost` |
| `429` | 订阅已达 8 个，关掉不用的软件 |
| 有歌名没有歌词 | 看 `lyrics.status`，并确认这首歌在 NeriPlayer 里能显示歌词 |
