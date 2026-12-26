[English](#english) | [中文](#中文)

# neri-update

## 中文

应用内增量更新。不依赖 Tauri 与项目内其它 crate；网络下载在默认开启的 `client` feature 里，发布工具用 `--no-default-features` 构建。

| 模块 | 职责 |
| --- | --- |
| `manifest` | 发布清单模型与结构校验（路径穿越、越界、大小写重名） |
| `signing` | Ed25519 签名与校验，私钥只在发布流水线里 |
| `codec` | SHA-256，完整 zstd 帧，以旧文件为前缀的 zstd 补丁 |
| `layout` | 识别安装形态：Windows NSIS 目录、macOS .app、Linux AppImage；其余给出不支持的原因 |
| `plan` | 比对本地文件哈希，逐文件决定不变 / 打补丁 / 下载完整内容 |
| `stage` | 下载、解码、校验后写入暂存目录，可断点续用 |
| `apply` | 原地替换并在失败时回滚；启动时清理让位文件 |
| `pack` | 发布侧：扫描安装后的文件树，生成 blob、补丁与平台清单 |
| `client` | HTTP Range 下载（服务器不支持 Range 时退回顺序读取），连不上、太慢或内容不对时换下一条线路 |
| `route` | 到 GitHub 的线路：先直连，用户开启后才加上第三方代理；关掉代理时停下正在用它的检查和下载 |

### GitHub 代理

默认关闭，允许哪些代理由界面通过 `update_set_proxies` 告诉后端，后端自己不带任何代理地址。代理是一个 https 前缀，完整的 GitHub 链接接在后面。

- **顺序**：清单每次先问 GitHub，再问代理，因为代理可能缓存着旧的。文件从上次走通的线路开始，然后是直连和其余代理。
- **什么时候换线路**：后面还有别的线路时，直连 8 秒、代理 12 秒没有回应就换；下载时 20 秒内收不到 128 KB 也换。已经收到的部分接着用。刚走通的线路多等一会儿，20 秒没有回应才换，但同样要看速度；别的线路都不行时，会回到只是慢的那条，慢慢下完。
- **校验不变**：清单和签名从同一条线路取，签名不对就当这条线路给错了；文件逐个比对清单里的 SHA-256，不符时换线路重取。
- **挡不住的情况**：代理可以一直给旧的、签名有效的清单，应用会以为已经是最新版本。直连能通时不受影响，因为每次都先问 GitHub。

### 发布资产

每个平台一份完整内容 blob（`*.update`，每个文件一个 zstd 帧），一份相对上一版本的补丁 blob（`*.from-<旧版本>.patch`），以及所有平台共用的 `neri-update.json` 与签名 `neri-update.json.sig`。客户端按清单里的 offset/length 用 Range 只取变化的文件；本地文件哈希与新版一致的直接跳过，所以即使没有补丁也只下载变化的文件。

### 替换策略

- Windows（NSIS，安装在 `%LOCALAPPDATA%`）：占用中的 exe/dll 先改名为 `*.neri-old` 让位，新文件改名到位；任一步失败按相反顺序还原。换位前先写下 `.neri-update-pending`，主程序排在最后换；中途断电时下次启动据此还原（或补完），不会带着半新半旧的文件运行。被杀毒软件短暂占用的文件会等它放手再换。
- macOS：在 `.app` 旁拼出完整的新包再整体换名，新包与发布包逐字节一致，ad-hoc 签名保持有效。清单校验通过后去掉新包的隔离标记，否则新主程序和旧包里带标记的动态库放在一起，系统可能拒绝加载。
- Linux AppImage：同目录写好新文件后 rename 覆盖。
- MSI、deb/rpm、Flatpak、从 DMG 或随机化路径运行时不做原地更新，界面引导到发布页。

### 签名密钥

```bash
cargo run -p neri-update --no-default-features --bin neri-update-tool -- keygen ~/neri-update.key
```

命令把私钥写进指定文件（权限 0600），把公钥打印到标准输出。公钥写进 `src-tauri/update-public-key.txt`；私钥存为仓库 Secret `NERI_UPDATE_SIGNING_KEY`，不要提交进仓库。公钥文件为空时应用内更新关闭，发布流水线跳过增量资产。

```bash
cargo test -p neri-update
```

## English

In-app incremental updates. No dependency on Tauri or other project crates; HTTP downloads live behind the default `client` feature, and the release tool builds with `--no-default-features`.

| Module | Responsibility |
| --- | --- |
| `manifest` | Release manifest model and structural validation (path traversal, out-of-range offsets, case-insensitive duplicates) |
| `signing` | Ed25519 signing and verification; the private key only exists in the release pipeline |
| `codec` | SHA-256, full zstd frames, and zstd patches that use the old file as a prefix |
| `layout` | Detects the install type: Windows NSIS directory, macOS .app, Linux AppImage; otherwise reports why in-place updates are unavailable |
| `plan` | Compares local file hashes and decides per file: unchanged, patch, or full download |
| `stage` | Downloads, decodes and verifies into a staging directory that later runs can reuse |
| `apply` | Swaps files in place with rollback on failure; cleans up set-aside files at startup |
| `pack` | Release side: scans the installed tree and writes blobs, patches and the platform manifest |
| `client` | HTTP Range downloads, falling back to sequential reads when the server ignores Range; moves on to the next route when one is unreachable, too slow, or returns wrong content |
| `route` | Routes to GitHub: direct first, third-party proxies only after the user turned them on; turning them off stops checks and downloads that use them |

### GitHub proxy

Off by default. The interface tells the backend which proxies are allowed through `update_set_proxies`; the backend has no proxy address of its own. A proxy is an https prefix with the full GitHub link after it.

- **Order**: the manifest is always requested from GitHub first and from proxies second, because a proxy may have an old copy cached. Files start with the route that worked last, followed by the direct route and the remaining proxies.
- **When to move on**: while other routes remain, no answer within 8 seconds (direct) or 12 seconds (proxy), or less than 128 KB in 20 seconds during a download. Data received so far is kept. The route that just worked gets 20 seconds to answer, and its speed is still watched. If no other route works, the download goes back to the one that was merely slow and finishes there.
- **Same checks**: the manifest and its signature come from the same route, and a bad signature counts as that route giving a wrong answer. Every file is compared with the SHA-256 in the manifest and fetched again from another route if it differs.
- **What this cannot stop**: a proxy can keep serving an old manifest with a valid signature, so the app believes it is up to date. This does not matter while GitHub can be reached, because GitHub is asked first.

### Release assets

Each platform gets one full-content blob (`*.update`, one zstd frame per file) and one patch blob against the previous release (`*.from-<old version>.patch`). All platforms share `neri-update.json` and its signature `neri-update.json.sig`. Clients fetch only the changed files with Range requests; files whose local hash already matches are skipped, so even without patches only changed files are downloaded.

### Swap strategy

- Windows (NSIS, installed under `%LOCALAPPDATA%`): in-use exe/dll files are renamed to `*.neri-old`, then new files are renamed into place; any failure restores everything in reverse order. The plan is written to `.neri-update-pending` first and the main executable is swapped last, so after a power cut the next launch rolls the update back (or finishes it) instead of running a mix of old and new files. Files briefly held by antivirus software are retried.
- macOS: a complete new bundle is assembled next to the `.app` and swapped in by rename. It is byte-identical to the released bundle, so the ad-hoc signature stays valid. Once the manifest check passes, the quarantine mark is removed from the new bundle; otherwise macOS may refuse to load libraries that still carry it next to the new executable.
- Linux AppImage: the new file is written in the same directory and renamed over the old one.
- MSI, deb/rpm, Flatpak, and apps running from a DMG or a translocated path are not updated in place; the UI points to the releases page.

### Signing key

```bash
cargo run -p neri-update --no-default-features --bin neri-update-tool -- keygen ~/neri-update.key
```

The command writes the private key to the given file (mode 0600) and prints the public key. Put the public key into `src-tauri/update-public-key.txt` and store the private key as the `NERI_UPDATE_SIGNING_KEY` repository secret; never commit it. With an empty public key file, in-app updates are off and the release pipeline skips the incremental assets.

```bash
cargo test -p neri-update
```
