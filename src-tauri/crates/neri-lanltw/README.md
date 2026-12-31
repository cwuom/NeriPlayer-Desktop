[English](#english) | [中文](#中文)

# neri-lanltw

## 中文

NeriPlayer 局域网一起听 v9 的协议和房间逻辑。宿主注入 `LanClock`，调用引擎方法后按 `take_outbox()` 的顺序发送消息。`net` 提供传输与发现，会话编排和播放器由宿主负责。

| 模块 | 职责 |
| --- | --- |
| `model`、`codec` | Android JSON 模型、默认值和消息校验 |
| `queue_transfer`、`room_queue` | 队列分片、重组、编辑、重复曲目与播放顺序 |
| `engine` | 成员管理、房间事件、权限和播放准备 |
| `policy`、`schedule`、`timing`、`ntp` | 播放策略、时钟校准、就绪屏障和传输期限 |
| `client`、`artwork` | 客户端准入与初始队列交接、共享封面引用 |
| `net` | WebSocket 服务端/客户端、会话媒体服务（Bearer 令牌 + Range）、上游中继和房间发现（macOS 走系统 DNS-SD，见 `neri-dnssd`；其他平台用 mdns-sd） |

按 Android 规则省略 JSON 默认值。HELLO 或 WELCOME 缺少 `protocolVersion` 时按 v2 读取。

成员因为来电等原因没有声音时，用 `AUDIO_SUSPENDED` 拒绝起播。主控不等它，其他设备照常切歌和跳转；它发来 `SYNC` 或按播放后重新算进来，对时完成后自动发的 `SYNC`（intent 为 `CLOCK`）除外。主控自己没有声音时整个房间仍会停下。

主控在队列状态里用 `acceptsBatch` 说明一次 `INSERT` 能带很多首歌，要么全部收下，要么一首都不收（队列最多 2000 首、2 MiB）。没有这个字段的旧版主控只能一首一首地发，两条编辑之间隔 25 毫秒，一次最多 100 首。

歌曲自然播完时，主控在 `LAN_TRACK_FINISHED` 里用 `lastInPlaylist` 说明它是不是队列里的最后一首，只看位置，与循环方式无关。房间引擎随后用 `LAN_TRACK_BOUNDARY` 通知所有设备，“播完当前曲目”和“播完当前歌单”的睡眠定时据此停下。旧版桌面主控不带这个字段，也就没有通知。

```bash
cargo test -p neri-lanltw
```

## English

The protocol and room logic for NeriPlayer LAN Listen Together v9. The host supplies a `LanClock` and sends messages in the order returned by `take_outbox()` after calling the engine. `net` provides transport and discovery; the host owns session orchestration and playback.

| Module | Responsibility |
| --- | --- |
| `model`, `codec` | Android JSON models, defaults, and message validation |
| `queue_transfer`, `room_queue` | Queue chunking, reassembly, edits, duplicate entries, and playback order |
| `engine` | Membership, room events, permissions, and playback preparation |
| `policy`, `schedule`, `timing`, `ntp` | Playback policy, clock alignment, readiness, and transfer deadlines |
| `client`, `artwork` | Client admission, initial queue handoff, and shared cover references |
| `net` | WebSocket server/client, session media server (Bearer token + Range), upstream relay, and room discovery (system DNS-SD on macOS via `neri-dnssd`, mdns-sd elsewhere) |

JSON defaults are omitted according to Android rules. A HELLO or WELCOME without `protocolVersion` is decoded as v2.

A member without sound, for example during a call, refuses a start with `AUDIO_SUSPENDED`. The host does not wait for it, and the other devices keep changing tracks and seeking. It counts again after it sends `SYNC` or presses play, except for the `SYNC` sent when its clock becomes ready (intent `CLOCK`). A host without sound still stops the whole room.

The host announces `acceptsBatch` in the queue state when one `INSERT` may carry many songs. It takes all of them or none (a queue holds at most 2000 songs and 2 MiB). Older hosts do not send the field: songs go out one by one, 25 ms apart and at most 100 at a time.

When a song ends by itself, the host sets `lastInPlaylist` in `LAN_TRACK_FINISHED` to say whether it was the last song of the queue. Only the position counts, not the repeat mode. The room engine then tells every device with `LAN_TRACK_BOUNDARY`, which is what stops the "End of current track" and "End of Queue" sleep timers. Older desktop hosts do not send the field, so there is no notice.

```bash
cargo test -p neri-lanltw
```

## BeatSync

时钟估算与调度沿用 Android 引入的 BeatSync `94c38ab` 算法。 Clock estimation and scheduling follow the BeatSync `94c38ab` algorithms used by Android.

MIT License

Copyright (c) 2025 freeman-jiang

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
