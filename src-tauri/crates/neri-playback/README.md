[English](#english) | [中文](#中文)

# neri-playback

## 中文

播放引擎。依赖 `neri-common`、`neri-model`、`neri-platform`（取流请求头策略）、`neri-neural`（人声分离与歌词对齐），不依赖 Tauri。

| 模块 | 职责 |
| --- | --- |
| `player` | `PlayerEngine`：cpal 输出、控制循环、交叉淡化与无缝切换；渲染线程优先级（Windows MMCSS、Linux 实时调度） |
| `player::device_changes` | 默认输出设备的变化：macOS CoreAudio 与 Windows `IMMNotificationClient` 由系统通知，通知不可用时和 Linux 上退回定时查询 |
| `remote` | 远程拉流：分段并发预取、磁盘缓存、seek 索引、`SymphoniaAudioDecoder` |
| `hls` | HLS 播放列表与分片（含加密分片） |
| `decoder` / `ffmpeg` | symphonia 解码，以及运行时加载 FFmpeg 的兜底解码 |
| `effects` / `dsp` / `dsp_settings` / `stretch` | 原生 DSP 音效链、参数与变速不变调；写进设备前的输出级安全限幅 |
| `analyzer` / `metrics` | 推给前端可视化的电平数据；输出回调与起播耗时指标 |
| `insight` | 本地情绪分析：从音频的节奏、频谱、曲内动态、和声与歌词词义估计一首歌的情绪和速度 |
| `queue` | 播放队列与随机/循环策略 |
| `media_session` | 系统媒体会话：Windows SMTC 与 macOS 正在播放经 souvlaki，Linux MPRIS 自己实现（`mpris/`） |
| `runtime` | 宿主注入的 tokio 运行时；未注入时（单元测试）惰性创建独立运行时 |

`build.rs` 用 `cc` 编译 `vendor/NeriPlayer-Core/native/dsp`（与手机端共用的 C++17 DSP 引擎）、`native/dsp`（给 Rust 用的 C 接口）和 `native/ffmpeg`（FFmpeg 运行时加载垫片，只依赖仓库内固定版本的头文件）。

约束：

- 宿主必须在启动时调用 `runtime::install`，让远程拉流与命令处理共用一个运行时和 reqwest 连接池。
- 宿主侧触碰 `PlayerEngine` 锁的命令走 `run_player_blocking`，不要在异步命令里直接持锁。
- 播放位置从 symphonia 解出的第一个样本数起，M4A 开头的编码空白也算在内。局域网房间改用 `GrowingAudioReader::counted_from_recording_start`：文件用编辑表或 `iTunSMPB` 写明空白时，从录音本身的开头数起，与 Android 一致。
- 音频/解码线程上不能 panic；测试用的音频样本在 `src/fixtures/`，生成方法见其中的 README。

```bash
cargo test -p neri-playback
```

## English

Playback engine. Depends on `neri-common`, `neri-model`, `neri-platform` (stream request header policy), and `neri-neural` (vocal separation and lyric alignment); not on Tauri.

| Module | Responsibility |
| --- | --- |
| `player` | `PlayerEngine`: cpal output, control loop, crossfade and gapless transitions; render thread priority (Windows MMCSS, Linux realtime scheduling) |
| `player::device_changes` | Default output device changes: notified by the system through CoreAudio on macOS and `IMMNotificationClient` on Windows; polled on Linux and whenever notifications are unavailable |
| `remote` | Remote streaming: concurrent ranged prefetch, disk cache, seek index, `SymphoniaAudioDecoder` |
| `hls` | HLS playlists and segments (including encrypted segments) |
| `decoder` / `ffmpeg` | symphonia decoding and the runtime-loaded FFmpeg fallback |
| `effects` / `dsp` / `dsp_settings` / `stretch` | Native DSP effect chain, parameters, and time stretching; output-stage safety limiter before the device |
| `analyzer` / `metrics` | Level data for frontend visualizers; output callback and startup latency metrics |
| `insight` | On-device mood analysis: estimates moods and tempo from rhythm, spectrum, in-track dynamics, harmony, and lyric wording |
| `queue` | Play queue with shuffle/repeat policies |
| `media_session` | System media session: Windows SMTC and macOS Now Playing through souvlaki, Linux MPRIS implemented here (`mpris/`) |
| `runtime` | Host-injected tokio runtime; falls back to a private runtime when none is installed (unit tests) |

`build.rs` compiles `vendor/NeriPlayer-Core/native/dsp` (the C++17 DSP engine shared with the phone app), `native/dsp` (its C interface for Rust), and `native/ffmpeg` (runtime FFmpeg loader shim that only needs the pinned headers in the repository) with `cc`.

Constraints:

- The host must call `runtime::install` at startup so remote streaming and command handling share one runtime and reqwest connection pool.
- Host commands that touch the `PlayerEngine` lock use `run_player_blocking`; never hold the lock inside an async command.
- Positions count from the first sample symphonia decodes, including the encoder delay at the start of an M4A. LAN rooms use `GrowingAudioReader::counted_from_recording_start` instead: when an edit list or `iTunSMPB` states the delay, positions count from the start of the recording itself, as on Android.
- Never panic on the audio/decode threads. Test audio samples live in `src/fixtures/`; see the README there for how they were generated.

```bash
cargo test -p neri-playback
```
