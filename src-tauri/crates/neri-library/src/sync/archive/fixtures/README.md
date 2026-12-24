# 同步归档测试向量 / Sync Archive Fixtures

本目录保存从 Android 端复制的冻结归档，为桌面端提供独立于自身编码器的跨端兼容性输入。

## 来源 / Provenance

测试向量来自 Android NeriPlayer 提交 `3e1abcb7` 的 `modules/sync/src/test/resources/sync/archive/{v3-frozen,v4-frozen}`，对应 Android 测试 `SyncArchiveVersionMigrationTest`。`v4-dislikes` 由 Android 提交 `6eb9ed1c` 的 `SyncArchiveRepository.prepare` 与 `SyncDataSerializer.serialize` 生成。`v5-android` 和 `v5-android-patched` 由 Android `feat/sync-v5` 分支的 `SyncArchiveV5InteropTest` 生成。`v5-android-moods` 由 Android `feat/sync-song-moods` 分支的 `SyncTrackMoodArchiveTest` 生成。

| 目录 | 内容与用途 |
| --- | --- |
| [v3-frozen](./v3-frozen/) | 冻结 V3 manifest、对象和历史二进制输入，验证旧归档读取与迁移 |
| [v4-frozen](./v4-frozen/) | 冻结 V4 manifest 和对象，验证现有归档读取与迁移后的数据保留 |
| [v4-dislikes](./v4-dislikes/) | 带「不喜欢」名单的 V4 归档与同一份数据的旧版单文件备份，验证清单头内名单的读取、合并与回写 |
| [v5-android](./v5-android/) | V5 manifest 和对象：30 首歌的歌词、最近播放、播放统计和两条旧歌词候选，验证基线、正文池引用与不可变的旧歌词来源 |
| [v5-android-patched](./v5-android-patched/) | 在 `v5-android` 之上删歌、加歌、改名后再次发布，验证相对基线的补丁和追加的正文组 |
| [v5-android-moods](./v5-android-moods/) | 600 首歌的播放统计，其中两首带情绪（`SyncTrackStat` 17 号字段），验证情绪原样读回与回写 |

前两组向量包含同一曲目的两份历史歌词、正文池、列式数字编码和不同历史日桶元数据。它们不是由桌面端编码器自行生成的往返测试数据，应保留来源版本和文件内容。

## 验证 / Verification

桌面回归入口是 [archive/mod.rs](../mod.rs) 中的 `android_frozen_v3_and_v4_archives_preserve_both_historical_variants`。该用例分别读取两组归档，检查历史歌词候选和日桶元数据，并在迁移为 V4 后重新读取检查。`v4-dislikes` 由 `android_dislike_lists_survive_reading_and_republishing` 读取。两组 V5 向量由 [archive/v5/tests.rs](../v5/tests.rs) 的 `republishing_an_unchanged_android_archive_uploads_nothing` 读取：内容没有改动时，桌面端再次发布必须得到完全相同的对象，因此记录顺序、字段顺序和默认值省略都要与 Android 一致。`sync/cloud.rs` 的 WebDAV 用例也使用 `v5-android`。

`the_desktop_archive_follows_the_same_contract` 用桌面端编码器写出同样的两次发布。设置环境变量 `NERI_CODEC_FIXTURE_DIR` 时，它会把归档保存到该目录的 `v5-desktop` 和 `v5-desktop-patched`，供 Android 端反向读取。

从仓库根目录运行这一针对性检查：

```bash
cargo test --manifest-path src-tauri/Cargo.toml --locked -p neri-library --lib android_frozen_v3_and_v4_archives_preserve_both_historical_variants
```

更新同步协议时，应保留冻结向量作为兼容基线。若引入新的 Android 来源向量，需记录来源提交，并补充相应解码或迁移断言。
