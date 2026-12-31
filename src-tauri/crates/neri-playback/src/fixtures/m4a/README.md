# 编码空白测试素材 / Encoder Delay Fixtures

供 [m4a_lead.rs](../../m4a_lead.rs) 和播放器测试使用：前 0.1 秒没有声音，之后是 0.2 秒 1 kHz 正弦波，44100 Hz 单声道 AAC-LC。全部由合成信号编码，不含外部音乐，遵循仓库许可证。

Used by [m4a_lead.rs](../../m4a_lead.rs) and the player tests: 0.1 s without sound, then 0.2 s of a 1 kHz sine, 44100 Hz mono AAC-LC. Encoded from a synthetic signal, no external music.

| 文件 / File | 空白 / Delay | 写在哪里 / Stated in | SHA-256 |
| --- | ---: | --- | --- |
| aac-onset-edit-list.m4a | 1024 | `elst` | 4f712e1ffe2ceb6d0e74b04c84af67ef90e0559d40cf0349d878a944b482a250 |
| aac-onset-itunsmpb.m4a | 2112 | `iTunSMPB` | e40e67158132bf1cf8c8d2ec633acb60fed041589ea896d19d45fd0b66449230 |

第一份由 FFmpeg 9.0.2 生成，第二份由 macOS 的 `afconvert` 生成 / The first comes from FFmpeg 9.0.2, the second from `afconvert` on macOS:

```bash
signal='aevalsrc=exprs=0.5*sin(2*PI*1000*t)*gte(t\,0.1):sample_rate=44100:duration=0.3'
ffmpeg -f lavfi -i "$signal" -c:a aac -b:a 48k -fflags +bitexact -flags:a +bitexact -map_metadata -1 aac-onset-edit-list.m4a
ffmpeg -f lavfi -i "$signal" -c:a pcm_s16le onset.wav
afconvert -f m4af -d aac -b 48000 onset.wav aac-onset-itunsmpb.m4a
```
