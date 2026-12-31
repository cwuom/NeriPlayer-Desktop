use std::collections::HashSet;

use super::archive::{
    self,
    approval::{self, SyncProtocolUpgrade},
    LoadedArchive, PreparedArchive, RemoteArchive,
};
use super::github_api::{GitHubApiClient, GitHubArchiveProof, GitHubHead};
use super::merge::{self, PendingRenames, SyncBase};
use super::models::{GitHubSyncConfig, SyncData, WebDavSyncConfig};
use super::webdav_archive::{self, Lease, RemoteFile, WebDavArchiveClient};
use super::{manager, serializer};
use neri_common::error::{AppError, AppResult};

const RETRIES: usize = 3;
const LEGACY_FILE: &str = "neriplayer-sync.json";
const LEGACY_BYTES: usize = 12 * 1024 * 1024;
/// 发布时写的协议
const PROTOCOL: u8 = 5;

struct Snapshot {
    data: SyncData,
    paths: HashSet<String>,
    /// 远端内容的协议，0 表示旧版单文件备份
    protocol: u8,
    /// 归档清单写在旧文件名下，内容没有变化也要发布到正式的清单文件名
    misplaced: bool,
    /// 远端还是旧协议时，升级前需要的确认
    challenge: Option<SyncProtocolUpgrade>,
    /// 远端的 V5 归档，再次发布只写相对它的改动
    archive: Option<RemoteArchive>,
    /// 远端写着本机文件的路径。增量发布会沿用原来的对象，要整份重写才能去掉
    has_local_files: bool,
    github_proof: Option<GitHubArchiveProof>,
}

impl Snapshot {
    fn archived(loaded: LoadedArchive, backend: &str, target: &str, content: &[u8]) -> Self {
        Self {
            challenge: (loaded.protocol < PROTOCOL).then(|| {
                SyncProtocolUpgrade::new(backend, target.into(), content, loaded.protocol)
            }),
            has_local_files: loaded.data.mentions_local_files(),
            data: loaded.data.without_local_files().with_shareable_covers(),
            paths: loaded.paths,
            protocol: loaded.protocol,
            misplaced: false,
            archive: loaded.remote,
            github_proof: None,
        }
    }

    /// 远端还是旧协议时，用户确认每台设备都已更新之前不同步（对齐 Android SyncProtocolUpgradeRepository）
    fn require_approval(&self) -> AppResult<()> {
        self.challenge.as_ref().map_or(Ok(()), approval::require)
    }
}

pub struct Completed {
    pub merged: SyncData,
    pub(super) pending_renames: PendingRenames,
    pub remote: Option<SyncData>,
    pub version: String,
    pub scope: String,
    pub uploaded: bool,
}

fn github_target(config: &GitHubSyncConfig, head: &GitHubHead) -> String {
    format!(
        "https://github.com/{}/{}@{}#repository={}&credential={}",
        config.owner,
        config.repo,
        head.branch,
        head.repository_id,
        archive::digest(config.token.as_bytes())
    )
}

async fn github_snapshot(
    api: &GitHubApiClient,
    config: &GitHubSyncConfig,
    head: &GitHubHead,
) -> AppResult<Option<Snapshot>> {
    let content = api
        .get_file_at_ref(
            &config.owner,
            &config.repo,
            archive::MANIFEST_FILE,
            &head.sha,
            archive::MAX_OBJECT_BYTES,
        )
        .await?;
    if let Some(content) = content {
        let proof = api
            .get_archive_proof(&config.owner, &config.repo, head)
            .await?;
        let loaded = archive::load_cached(
            &content,
            |path| {
                let proof = &proof;
                async move {
                    if !proof.object_ids.contains_key(&path) {
                        return Err(AppError::NotFound(
                            "GitHub archive object missing from fixed commit".into(),
                        ));
                    }
                    let compressed = api
                        .get_file_at_ref(
                            &config.owner,
                            &config.repo,
                            &path,
                            &head.sha,
                            archive::MAX_OBJECT_BYTES,
                        )
                        .await?
                        .ok_or_else(|| {
                            AppError::Other("GitHub archive closure has a missing object".into())
                        })?;
                    if !proof.verify_cached(&path, &compressed)? {
                        return Err(AppError::Other(
                            "GitHub archive object differs from its fixed commit tree".into(),
                        ));
                    }
                    Ok(compressed)
                }
            },
            |path, compressed| Ok(proof.verify_cached(path, compressed)?),
        )
        .await?;
        return Ok(Some(Snapshot {
            github_proof: Some(proof),
            ..Snapshot::archived(loaded, "github", &github_target(config, head), &content)
        }));
    }
    for filename in serializer::legacy_backup_filenames(config.data_saver) {
        if let Some(content) = api
            .get_file_at_ref(
                &config.owner,
                &config.repo,
                filename,
                &head.sha,
                LEGACY_BYTES,
            )
            .await?
        {
            let snapshot = legacy_snapshot(
                "github",
                &github_target(config, head),
                &content,
                |path| async move {
                    api.get_file_at_ref(
                        &config.owner,
                        &config.repo,
                        &path,
                        &head.sha,
                        archive::MAX_OBJECT_BYTES,
                    )
                    .await?
                    .ok_or_else(|| {
                        AppError::Other("GitHub archive closure has a missing object".into())
                    })
                },
            )
            .await?;
            return Ok(Some(snapshot));
        }
    }
    Ok(None)
}

/// 旧文件名下读到的内容：通常是旧版单文件备份，也可能是 Android 写在旧文件名下的归档清单。
/// 后者按归档读出，并强制发布到正式的清单文件名（对齐 Android）
async fn legacy_snapshot<F, Fut>(
    backend: &str,
    target: &str,
    content: &[u8],
    fetch: F,
) -> AppResult<Snapshot>
where
    F: Fn(String) -> Fut,
    Fut: std::future::Future<Output = AppResult<Vec<u8>>>,
{
    if archive::is_manifest(content) {
        let loaded = archive::load(content, fetch).await?;
        return Ok(Snapshot {
            misplaced: true,
            ..Snapshot::archived(loaded, backend, target, content)
        });
    }
    Ok(Snapshot {
        data: serializer::deserialize(content)?
            .without_local_files()
            .with_shareable_covers(),
        paths: HashSet::new(),
        protocol: 0,
        misplaced: false,
        challenge: Some(SyncProtocolUpgrade::new(backend, target.into(), content, 0)),
        archive: None,
        has_local_files: false,
        github_proof: None,
    })
}

/// 一次读到的 WebDAV 远端：有清单时以清单为准，否则看旧文件
#[derive(Default)]
struct WebDavRemote {
    manifest: Option<RemoteFile>,
    legacy_fingerprint: Option<String>,
    snapshot: Option<Snapshot>,
}

async fn webdav_remote(
    api: &WebDavArchiveClient,
    lease: Option<&Lease>,
) -> AppResult<WebDavRemote> {
    if let Some(file) = api
        .get(archive::MANIFEST_FILE, lease, archive::MAX_OBJECT_BYTES)
        .await?
    {
        let loaded = archive::load_cached(
            &file.content,
            |path| async move {
                api.get(&path, lease, archive::MAX_OBJECT_BYTES)
                    .await?
                    .map(|file| file.content)
                    .ok_or_else(|| {
                        AppError::Other("WebDAV archive closure has a missing object".into())
                    })
            },
            |_, _| Ok(false),
        )
        .await?;
        let snapshot = Snapshot::archived(loaded, "webdav", &api.target(), &file.content);
        return Ok(WebDavRemote {
            manifest: Some(file),
            snapshot: Some(snapshot),
            ..Default::default()
        });
    }
    if let Some(file) = api.get(LEGACY_FILE, lease, LEGACY_BYTES).await? {
        let snapshot = legacy_snapshot("webdav", &api.target(), &file.content, |path| async move {
            api.get(&path, lease, archive::MAX_OBJECT_BYTES)
                .await?
                .map(|file| file.content)
                .ok_or_else(|| {
                    AppError::Other("WebDAV archive closure has a missing object".into())
                })
        })
        .await?;
        return Ok(WebDavRemote {
            legacy_fingerprint: Some(file.fingerprint),
            snapshot: Some(snapshot),
            ..Default::default()
        });
    }
    Ok(WebDavRemote::default())
}

/// 清单还不存在时，旧版应用可能刚写过旧文件；内容变了就重新读取合并，不能盖过去（对齐 Android）
async fn require_unchanged_legacy_file(
    api: &WebDavArchiveClient,
    lease: Option<&Lease>,
    remote: &WebDavRemote,
) -> AppResult<()> {
    if remote.manifest.is_some() {
        return Ok(());
    }
    let current = api.get(LEGACY_FILE, lease, LEGACY_BYTES).await?;
    if current.map(|file| file.fingerprint) != remote.legacy_fingerprint {
        return Err(webdav_archive::conflict(
            "legacy backup changed before publication",
        ));
    }
    Ok(())
}

pub async fn inspect_github_upgrade(
    http: &reqwest::Client,
    config: &GitHubSyncConfig,
) -> AppResult<Option<SyncProtocolUpgrade>> {
    let api = GitHubApiClient::new(http, &config.token);
    let head = api.get_repository_head(&config.owner, &config.repo).await?;
    Ok(github_snapshot(&api, config, &head)
        .await?
        .and_then(|snapshot| snapshot.challenge))
}

pub async fn inspect_webdav_upgrade(
    http: &reqwest::Client,
    config: &WebDavSyncConfig,
) -> AppResult<Option<SyncProtocolUpgrade>> {
    let api = WebDavArchiveClient::new(http, config)?;
    Ok(webdav_remote(&api, None)
        .await?
        .snapshot
        .and_then(|snapshot| snapshot.challenge))
}

/// 远端已经是新协议或者被清空，之前的升级许可就不再有效
fn drop_stale_approval(backend: &str, target: &str, snapshot: Option<&Snapshot>) -> AppResult<()> {
    if snapshot.is_some_and(|snapshot| snapshot.challenge.is_some()) {
        return Ok(());
    }
    approval::consume(backend, target)
}

/// 一轮同步的合并结果，以及需要发布时已经编码好的归档
struct Plan {
    /// 要写回本机的样子；系统歌单和 `pending_renames` 里的歌单留着本机的名字，上传的那份用的是远端的
    merged: SyncData,
    pending_renames: PendingRenames,
    upload: Option<PreparedArchive>,
}

async fn plan(
    local: &SyncData,
    snapshot: Option<&Snapshot>,
    last_sync_time: i64,
    base: &SyncBase,
) -> AppResult<Plan> {
    if let Some(snapshot) = snapshot {
        snapshot.require_approval()?;
    }
    if let Some(snapshot) = snapshot {
        merge::remember_untokened(local, &snapshot.data);
    }
    let merged = snapshot
        .map(|snapshot| merge::three_way_merge(local, &snapshot.data, last_sync_time, base))
        .unwrap_or_else(|| local.normalized_for_sync());
    let pending_renames = snapshot
        .map(|snapshot| merge::pending_renames(local, &snapshot.data, last_sync_time, base))
        .unwrap_or_default();
    let mut cloud_names = snapshot
        .map(|snapshot| merge::system_names(local, &snapshot.data))
        .unwrap_or_default();
    cloud_names.extend(pending_renames.clone());
    // 只在本机有效的封面不上传（对齐 Android），是否有变化也按上传副本判断，免得每轮都重传
    let mut shareable = merged.with_shareable_covers();
    rename_playlists(&mut shareable, &cloud_names);
    let remote = snapshot.and_then(|snapshot| snapshot.archive.as_ref());
    let published = snapshot.filter(|_| remote.is_some());
    if let Some(snapshot) = published {
        archive::replace_legacy_candidates(&mut shareable, &snapshot.data);
    }
    let upload = snapshot.is_none_or(|snapshot| {
        snapshot.misplaced
            || snapshot.protocol < PROTOCOL
            || merge::has_data_changed(&snapshot.data, &shareable)
    });
    if !upload {
        return Ok(Plan {
            merged,
            pending_renames,
            upload: None,
        });
    }
    let remote = remote.filter(|_| snapshot.is_some_and(|snapshot| !snapshot.has_local_files));
    let prepared = archive::prepare(&shareable, remote, Some(uuid::Uuid::new_v4().to_string()))?;
    let mut checked =
        archive::load(&prepared.content, |path| {
            std::future::ready(
                prepared.objects.get(&path).cloned().ok_or_else(|| {
                    AppError::Other("Prepared archive closure missing object".into())
                }),
            )
        })
        .await?
        .data;
    if published.is_some() {
        archive::replace_legacy_candidates(&mut checked, &merged);
    }
    let own_names = merged
        .playlists
        .iter()
        .filter(|playlist| cloud_names.contains_key(&playlist.id))
        .map(|playlist| (playlist.id.clone(), playlist.name.clone()))
        .collect();
    rename_playlists(&mut checked, &own_names);
    keep_local_covers(&mut checked, &merged);
    Ok(Plan {
        merged: checked,
        pending_renames,
        upload: Some(prepared),
    })
}

/// 本机的封面没有传上去，读回来的是空的，写回本机之前要补上
fn keep_local_covers(data: &mut SyncData, local: &SyncData) {
    for playlist in &mut data.favorite_playlists {
        let same = local
            .favorite_playlists
            .iter()
            .find(|own| own.id == playlist.id && own.source == playlist.source);
        if let Some(own) = same.filter(|own| {
            !own.cover_url.is_empty() && !super::models::is_shareable_cover_url(&own.cover_url)
        }) {
            playlist.cover_url.clone_from(&own.cover_url);
        }
    }
}

fn rename_playlists(data: &mut SyncData, names: &PendingRenames) {
    for playlist in &mut data.playlists {
        if let Some(name) = names.get(&playlist.id) {
            playlist.name.clone_from(name);
        }
    }
}

pub(super) async fn github(
    http: &reqwest::Client,
    config: &GitHubSyncConfig,
    local: &SyncData,
    epoch: u64,
) -> AppResult<Completed> {
    let api = GitHubApiClient::new(http, &config.token);
    for attempt in 0..=RETRIES {
        manager::ensure_local_playlist_epoch(epoch)?;
        let head = api.get_repository_head(&config.owner, &config.repo).await?;
        let snapshot = github_snapshot(&api, config, &head).await?;
        let target = github_target(config, &head);
        drop_stale_approval("github", &target, snapshot.as_ref())?;
        let scope = format!("github-{}", archive::digest(target.as_bytes()));
        let base = manager::load_base_snapshot(&scope)?;
        let Plan {
            merged,
            pending_renames,
            upload,
        } = plan(local, snapshot.as_ref(), config.last_sync_time, &base).await?;
        let Some(prepared) = upload else {
            return Ok(Completed {
                merged,
                pending_renames,
                remote: snapshot.map(|snapshot| snapshot.data),
                version: head.sha,
                scope,
                uploaded: false,
            });
        };
        manager::ensure_local_playlist_epoch(epoch)?;
        manager::note_publishing(local, &merged, &pending_renames, &scope)?;
        let verified = snapshot
            .as_ref()
            .map(|snapshot| snapshot.paths.clone())
            .unwrap_or_default();
        match api
            .publish_archive_with_proof(
                &config.owner,
                &config.repo,
                &head,
                &prepared,
                &verified,
                snapshot
                    .as_ref()
                    .and_then(|snapshot| snapshot.github_proof.as_ref()),
            )
            .await
        {
            Ok(version) => {
                // 远端已经改写，许可到此用完；后面的回读失败也不能留着它再升级一次
                approval::consume("github", &target)?;
                manager::confirm_published(local, &merged, &pending_renames, &scope)?;
                let committed = api
                    .get_file_at_ref(
                        &config.owner,
                        &config.repo,
                        archive::MANIFEST_FILE,
                        &version,
                        archive::MAX_OBJECT_BYTES,
                    )
                    .await?
                    .ok_or_else(|| AppError::Other("Committed GitHub manifest missing".into()))?;
                if committed != prepared.content {
                    return Err(AppError::Other(
                        "GitHub publication content mismatch".into(),
                    ));
                }
                // 原闭包已按固定提交验证，新对象由原子发布回执确认，避免再次下载整份归档
                return Ok(Completed {
                    merged,
                    pending_renames,
                    remote: snapshot.map(|snapshot| snapshot.data),
                    version,
                    scope,
                    uploaded: true,
                });
            }
            Err(error) if error.is_content_conflict() && attempt < RETRIES => {
                tokio::time::sleep(std::time::Duration::from_millis(200 * (attempt as u64 + 1)))
                    .await
            }
            Err(error) => return Err(error.into()),
        }
    }
    Err(AppError::Other(
        "GitHub archive conflict retry budget exhausted".into(),
    ))
}

pub(super) async fn webdav(
    http: &reqwest::Client,
    config: &WebDavSyncConfig,
    local: &SyncData,
    epoch: u64,
) -> AppResult<Completed> {
    webdav_with_epoch_guard(http, config, local, || {
        manager::ensure_local_playlist_epoch(epoch)
    })
    .await
}

async fn webdav_with_epoch_guard(
    http: &reqwest::Client,
    config: &WebDavSyncConfig,
    local: &SyncData,
    ensure_epoch: impl Fn() -> AppResult<()>,
) -> AppResult<Completed> {
    let api = WebDavArchiveClient::new(http, config)?;
    let scope = format!("webdav-{}", api.scope());
    let base = manager::load_base_snapshot(&scope)?;
    let lease = api.acquire_lease().await?;
    let operation = async {
        for attempt in 0..=RETRIES {
            ensure_epoch()?;
            let remote = webdav_remote(&api, lease.as_ref()).await?;
            let snapshot = remote.snapshot.as_ref();
            drop_stale_approval("webdav", &api.target(), snapshot)?;
            // 拿不到锁的服务器也能迁移旧单文件（对齐 Android）：清单以 If-None-Match: * 只创建不覆盖，
            // 写清单前再核对一次旧文件；旧客户端之后的写入由"所有设备已更新"确认兜底
            let Plan {
                merged,
                pending_renames,
                upload,
            } = plan(local, snapshot, config.last_sync_time, &base).await?;
            let verified = snapshot
                .map(|snapshot| snapshot.paths.clone())
                .unwrap_or_default();
            let Some(prepared) = upload else {
                let observed = remote.manifest.unwrap();
                return Ok((
                    Completed {
                        merged,
                        pending_renames,
                        remote: remote.snapshot.map(|snapshot| snapshot.data),
                        version: observed.fingerprint.clone(),
                        scope: scope.clone(),
                        uploaded: false,
                    },
                    observed,
                    verified,
                    HashSet::new(),
                ));
            };
            ensure_epoch()?;
            let publication = async {
                let lease = lease.as_ref();
                let observed = remote.manifest.as_ref();
                // 旧文件变了就不必上传；上传可能要很久，写清单前还要再核对一次
                require_unchanged_legacy_file(&api, lease, &remote).await?;
                api.put_objects(&prepared, observed, &verified, lease)
                    .await?;
                require_unchanged_legacy_file(&api, lease, &remote).await?;
                manager::note_publishing(local, &merged, &pending_renames, &scope)?;
                let written = api.put_manifest(&prepared, observed, lease).await?;
                let published = api.published_manifest(&prepared, lease).await;
                let replaced =
                    matches!(&published, Err(error) if webdav_archive::is_conflict(error));
                // 除非刚写好就被别人覆盖，远端都已经改写，许可到此用完；
                // 这次回读以及后面的核对、整理或解锁失败，也不能留着它再升级一次
                if published.is_ok() || (written && !replaced) {
                    approval::consume("webdav", &api.target())?;
                    manager::confirm_published(local, &merged, &pending_renames, &scope)?;
                }
                published
            };
            match publication.await {
                Ok(published) => {
                    let loaded = archive::load(&published.content, |path| {
                        let api = &api;
                        let lease = lease.as_ref();
                        async move {
                            api.get(&path, lease, archive::MAX_OBJECT_BYTES)
                                .await?
                                .map(|file| file.content)
                                .ok_or_else(|| {
                                    AppError::Other(
                                        "Published WebDAV closure missing object".into(),
                                    )
                                })
                        }
                    })
                    .await?;
                    if loaded.paths != prepared.objects.keys().cloned().collect() {
                        return Err(AppError::Other(
                            "WebDAV publication closure mismatch".into(),
                        ));
                    }
                    let latest = api
                        .get(
                            archive::MANIFEST_FILE,
                            lease.as_ref(),
                            archive::MAX_OBJECT_BYTES,
                        )
                        .await?
                        .ok_or_else(|| {
                            AppError::Other("Published WebDAV manifest missing".into())
                        })?;
                    if latest.fingerprint != published.fingerprint || latest.etag != published.etag
                    {
                        return Err(AppError::Other(
                            "WebDAV publication changed during validation".into(),
                        ));
                    }
                    return Ok((
                        Completed {
                            merged,
                            pending_renames,
                            remote: remote.snapshot.map(|snapshot| snapshot.data),
                            version: published.fingerprint.clone(),
                            scope: scope.clone(),
                            uploaded: true,
                        },
                        published,
                        loaded.paths,
                        verified,
                    ));
                }
                // 持锁时也可能遇到不认锁的写入者，同样重读重合并（对齐 Android SyncUploadRetryExecutor）
                Err(error) if webdav_archive::is_conflict(&error) && attempt < RETRIES => {
                    tokio::time::sleep(std::time::Duration::from_millis(200 * (attempt as u64 + 1)))
                        .await
                }
                Err(error) => return Err(error),
            }
        }
        Err(AppError::Other(
            "WebDAV archive conflict retry budget exhausted".into(),
        ))
    }
    .await;
    let operation = match operation {
        Ok((mut completed, published, paths, replaced)) => {
            match api
                .maintain_gc(&published, &paths, &replaced, lease.as_ref())
                .await
            {
                Ok(current) => {
                    completed.version = current.fingerprint.clone();
                    Ok((completed, current, paths))
                }
                Err(error) => Err(error),
            }
        }
        Err(error) => Err(error),
    };
    let released = if let Some(lease) = lease.as_ref() {
        lease.release().await
    } else {
        Ok(())
    };
    let (completed, published, paths) = operation?;
    if let Err(error) = released {
        if webdav_archive::is_recoverable_release_failure(&error) {
            api.verify_release_recovery(&published, &paths).await?;
        } else {
            return Err(error);
        }
    }
    Ok(completed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sync::models::{SyncPlaylist, SyncSong};
    use std::collections::BTreeMap;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tokio::test]
    async fn github_snapshot_reads_and_checks_objects_against_the_fixed_commit_tree() {
        use sha1::{Digest, Sha1};
        for damaged in [false, true] {
            let prepared = archive::prepare(&library(), None, None).unwrap();
            let head = GitHubHead {
                branch: "main".into(),
                sha: "1".repeat(40),
                repository_id: "repository".into(),
            };
            let tree = "2".repeat(40);
            let mut routes = BTreeMap::from([
                (
                    format!("/repos/owner/repo/contents/{}", archive::MANIFEST_FILE),
                    prepared.content.clone(),
                ),
                (
                    format!("/repos/owner/repo/git/commits/{}", head.sha),
                    serde_json::to_vec(&serde_json::json!({"sha":head.sha,"tree":{"sha":tree}}))
                        .unwrap(),
                ),
            ]);
            let entries: Vec<_> = prepared.objects.iter().map(|(path, bytes)| {
                let mut hash = Sha1::new();
                hash.update(format!("blob {}\0", bytes.len()).as_bytes());
                hash.update(bytes);
                serde_json::json!({"path":path,"type":"blob","mode":"100644","sha":if damaged { "0".repeat(40) } else { hex::encode(hash.finalize()) }})
            }).collect();
            routes.insert(
                format!("/repos/owner/repo/git/trees/{tree}"),
                serde_json::to_vec(
                    &serde_json::json!({"sha":tree,"truncated":false,"tree":entries}),
                )
                .unwrap(),
            );
            for (path, bytes) in &prepared.objects {
                routes.insert(format!("/repos/owner/repo/contents/{path}"), bytes.clone());
            }
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            let (stop, mut stopped) = tokio::sync::oneshot::channel();
            let server = tokio::spawn(async move {
                let mut requests = Vec::new();
                loop {
                    let (mut socket, _) = tokio::select! {
                        _ = &mut stopped => break,
                        incoming = listener.accept() => incoming.unwrap(),
                    };
                    let mut request = Vec::new();
                    let mut buffer = [0; 2048];
                    while !request.windows(4).any(|part| part == b"\r\n\r\n") {
                        let count = socket.read(&mut buffer).await.unwrap();
                        if count == 0 {
                            break;
                        }
                        request.extend_from_slice(&buffer[..count]);
                    }
                    let request = String::from_utf8(request).unwrap();
                    let target = request.split_whitespace().nth(1).unwrap();
                    let path = target.split('?').next().unwrap();
                    let body = routes.get(path).expect("unexpected GitHub archive request");
                    let response = format!(
                        "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    socket.write_all(response.as_bytes()).await.unwrap();
                    socket.write_all(body).await.unwrap();
                    socket.shutdown().await.unwrap();
                    requests.push(request);
                }
                requests
            });
            let http = reqwest::Client::builder().no_proxy().build().unwrap();
            let api = GitHubApiClient::new_with_api_base(&http, "fixture", &base);
            let config = GitHubSyncConfig {
                owner: "owner".into(),
                repo: "repo".into(),
                ..Default::default()
            };
            let result = github_snapshot(&api, &config, &head).await;
            stop.send(()).unwrap();
            let requests = server.await.unwrap();
            if damaged {
                assert!(result
                    .err()
                    .unwrap()
                    .to_string()
                    .contains("fixed commit tree"));
            } else {
                let snapshot = result.unwrap().unwrap();
                assert_eq!(snapshot.paths, prepared.objects.keys().cloned().collect());
                assert!(snapshot.github_proof.is_some());
                assert_eq!(requests.len(), 3 + prepared.objects.len());
            }
            for request in requests
                .iter()
                .filter(|request| request.contains("/contents/"))
            {
                assert!(request.contains(&format!("ref={}", head.sha)));
            }
        }
    }

    struct LegacyServerResult {
        requests: Vec<Vec<u8>>,
        files: BTreeMap<String, Vec<u8>>,
    }

    const COLLECTION: &[u8] = b"<d:multistatus xmlns:d=\"DAV:\"><d:response><d:href>/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop><d:status>HTTP/1.1 200 OK</d:status></d:propstat></d:response></d:multistatus>";

    struct LegacyServer {
        http: reqwest::Client,
        config: WebDavSyncConfig,
        challenge: SyncProtocolUpgrade,
        shutdown: tokio::sync::oneshot::Sender<()>,
        task: tokio::task::JoinHandle<LegacyServerResult>,
    }

    impl LegacyServer {
        async fn finish(self) -> LegacyServerResult {
            let _ = self.shutdown.send(());
            self.task.await.unwrap()
        }
    }

    /// 同步途中服务器上的文件被别人怎样改动
    #[derive(Clone, Copy, PartialEq)]
    enum Interference {
        Never,
        /// 旧客户端在第一次读取之后改写旧文件
        LegacyAfterFirstRead,
        /// 旧客户端在上传期间改写旧文件
        LegacyDuringUpload,
        /// 新清单刚写好就被删掉，只剩原来的旧文件
        ManifestRemoved,
        /// 清单写好了，第一次读回却失败
        ReadBackFails,
        /// 清单写好了，回应却在路上变成了错误
        ResponseLost,
        /// 服务器只是接受了清单，最后没有写成，第一次读回也失败
        AcceptedButNotWritten,
    }

    /// 只有旧版单文件的 WebDAV 目录
    async fn legacy_server(finite_lease: bool, interference: Interference) -> LegacyServer {
        let legacy = serde_json::to_vec(&SyncData::default()).unwrap();
        let files = BTreeMap::from([(LEGACY_FILE.to_string(), legacy)]);
        webdav_server(finite_lease, interference, files).await
    }

    async fn webdav_server(
        finite_lease: bool,
        interference: Interference,
        mut files: BTreeMap<String, Vec<u8>>,
    ) -> LegacyServer {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let config = WebDavSyncConfig {
            server_url: format!("http://{address}/"),
            username: uuid::Uuid::new_v4().to_string(),
            password: "fixture-password".into(),
            ..Default::default()
        };
        let http = reqwest::Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .unwrap();
        let api = WebDavArchiveClient::new(&http, &config).unwrap();
        let legacy = files.get(LEGACY_FILE).cloned();
        let challenge =
            SyncProtocolUpgrade::new("webdav", api.target(), &legacy.unwrap_or_default(), 0);
        let (shutdown, mut stopped) = tokio::sync::oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            let mut requests = Vec::new();
            let mut manifest_sent = false;
            let mut failed = false;
            loop {
                let (mut socket, _) = tokio::select! {
                    accepted = tokio::time::timeout(std::time::Duration::from_secs(5), listener.accept()) => {
                        accepted.unwrap().unwrap()
                    }
                    _ = &mut stopped => break,
                };
                let mut request = Vec::new();
                let end = loop {
                    let mut chunk = [0_u8; 8192];
                    let count = tokio::time::timeout(
                        std::time::Duration::from_secs(5),
                        socket.read(&mut chunk),
                    )
                    .await
                    .unwrap()
                    .unwrap();
                    assert!(count > 0, "fixture request ended before its body");
                    request.extend_from_slice(&chunk[..count]);
                    if let Some(end) = request
                        .windows(4)
                        .position(|bytes| bytes == b"\r\n\r\n")
                        .map(|index| index + 4)
                    {
                        let length = String::from_utf8_lossy(&request[..end])
                            .lines()
                            .filter_map(|line| line.split_once(':'))
                            .find(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                            .map(|(_, value)| value.trim().parse::<usize>().unwrap())
                            .unwrap_or(0);
                        if request.len() >= end + length {
                            break end;
                        }
                    }
                };
                let header = String::from_utf8_lossy(&request[..end]);
                let mut first = header.lines().next().unwrap().split_whitespace();
                let method = first.next().unwrap();
                let path = first.next().unwrap().trim_start_matches('/');
                let (status, extra, body) = match method {
                    "LOCK" if finite_lease => ("200 OK", "Lock-Token: <12345>\r\n", b"<d:prop xmlns:d=\"DAV:\"><d:lockdiscovery><d:activelock><d:lockscope><d:exclusive/></d:lockscope><d:locktype><d:write/></d:locktype><d:depth>infinity</d:depth><d:timeout>Second-300</d:timeout><d:locktoken><d:href>12345</d:href></d:locktoken></d:activelock></d:lockdiscovery></d:prop>".to_vec()),
                    "LOCK" => ("405 Method Not Allowed", "", Vec::new()),
                    "GET" => match files.get(path) {
                        Some(body) => ("200 OK", "ETag: W/\"fixture\"\r\n", body.clone()),
                        None => ("404 Not Found", "", Vec::new()),
                    },
                    "PUT"
                        if interference == Interference::AcceptedButNotWritten
                            && !manifest_sent
                            && path == archive::MANIFEST_FILE =>
                    {
                        ("202 Accepted", "", Vec::new())
                    }
                    "PUT" => {
                        files.insert(path.to_string(), request[end..].to_vec());
                        ("201 Created", "", Vec::new())
                    }
                    "UNLOCK" => ("204 No Content", "", Vec::new()),
                    "PROPFIND" => ("207 Multi-Status", "", COLLECTION.to_vec()),
                    _ => panic!("unexpected fixture method {method}"),
                };
                manifest_sent |= method == "PUT" && path == archive::MANIFEST_FILE;
                let failing_method = match interference {
                    Interference::ReadBackFails | Interference::AcceptedButNotWritten => "GET",
                    Interference::ResponseLost => "PUT",
                    _ => "",
                };
                let fails = manifest_sent
                    && !failed
                    && method == failing_method
                    && path == archive::MANIFEST_FILE;
                failed |= fails;
                let (status, body) = if fails {
                    ("502 Bad Gateway", Vec::new())
                } else {
                    (status, body)
                };
                let rewrites_source = match interference {
                    Interference::LegacyAfterFirstRead => method == "GET" && path == LEGACY_FILE,
                    Interference::LegacyDuringUpload => {
                        method == "PUT" && path != archive::MANIFEST_FILE
                    }
                    _ => false,
                };
                // 发布函数自己会先读回一次，之后的核对才发现清单没了
                if interference == Interference::ManifestRemoved
                    && method == "GET"
                    && path == archive::MANIFEST_FILE
                {
                    files.remove(path);
                }
                let mut response = format!(
                    "HTTP/1.1 {status}\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                )
                .into_bytes();
                response.extend_from_slice(&body);
                requests.push(request);
                socket.write_all(&response).await.unwrap();
                socket.shutdown().await.unwrap();
                if rewrites_source {
                    files.insert(
                        LEGACY_FILE.to_string(),
                        serde_json::to_vec(&library()).unwrap(),
                    );
                }
            }
            LegacyServerResult { requests, files }
        });
        LegacyServer {
            http,
            config,
            challenge,
            shutdown,
            task,
        }
    }

    #[tokio::test]
    async fn a_manifest_under_a_legacy_name_is_loaded_as_an_archive_and_republished() {
        let prepared = archive::prepare(&library(), None, None).unwrap();
        let objects = prepared.objects.clone();
        let snapshot = legacy_snapshot("webdav", "target", &prepared.content, |path| {
            std::future::ready(
                objects
                    .get(&path)
                    .cloned()
                    .ok_or_else(|| AppError::Other("fixture closure missing".into())),
            )
        })
        .await
        .unwrap();
        assert!(
            snapshot.misplaced,
            "a misplaced manifest must be republished under the real name"
        );
        assert_eq!(snapshot.protocol, 5);
        assert!(
            snapshot.challenge.is_none(),
            "current-format content needs no upgrade confirmation"
        );
        assert_eq!(
            snapshot.paths,
            prepared.objects.keys().cloned().collect::<HashSet<_>>()
        );

        let legacy = serde_json::to_vec(&SyncData::default()).unwrap();
        let snapshot = legacy_snapshot("webdav", "target", &legacy, |_| {
            std::future::ready(Err(AppError::Other("a JSON backup has no closure".into())))
        })
        .await
        .unwrap();
        assert_eq!(snapshot.protocol, 0);
        assert!(!snapshot.misplaced);
        assert_eq!(
            snapshot
                .challenge
                .map(|challenge| challenge.source_protocol),
            Some(0)
        );
    }

    #[tokio::test]
    async fn legacy_webdav_upgrade_without_collection_lease_publishes_create_only() {
        let server = legacy_server(false, Interference::Never).await;
        let challenge = server.challenge.clone();
        approval::approve_verified(&challenge, Some(&challenge)).unwrap();
        let completed =
            webdav_with_epoch_guard(&server.http, &server.config, &library(), || Ok(()))
                .await
                .unwrap();
        assert!(completed.uploaded);
        let served = server.finish().await;
        assert!(served.files.contains_key(archive::MANIFEST_FILE));
        let puts: Vec<_> = served
            .requests
            .iter()
            .map(|request| String::from_utf8_lossy(request).to_ascii_lowercase())
            .filter(|request| request.starts_with("put "))
            .collect();
        let manifest_put = format!("put /{} ", archive::MANIFEST_FILE);
        assert!(puts.iter().any(|put| put.starts_with(&manifest_put)));
        for put in &puts {
            assert!(
                put.contains("if-none-match: *\r\n"),
                "without a lease every write is create-only"
            );
            assert!(!put.contains("\r\nif: <"));
        }
        assert!(
            approval::require(&challenge).is_err(),
            "a completed upgrade consumes its approval"
        );
    }

    /// 已经写出过新清单，许可就用完了：远端随后退回旧文件时要重新确认，不能悄悄再升级一次
    #[tokio::test]
    async fn an_upgrade_that_fails_after_publication_still_uses_up_its_approval() {
        for finite_lease in [false, true] {
            let server = legacy_server(finite_lease, Interference::ManifestRemoved).await;
            let challenge = server.challenge.clone();
            approval::approve_verified(&challenge, Some(&challenge)).unwrap();
            for expected in [
                "Published WebDAV manifest missing",
                "SYNC_PROTOCOL_UPGRADE_REQUIRED:",
            ] {
                let error =
                    match webdav_with_epoch_guard(&server.http, &server.config, &library(), || {
                        Ok(())
                    })
                    .await
                    {
                        Ok(_) => panic!("the published manifest is gone"),
                        Err(error) => error.to_string(),
                    };
                assert!(error.starts_with(expected), "{error}");
            }
            // 歌单名也已经发布出去，下次同步不能再当成本机单独改过名
            let api = WebDavArchiveClient::new(&server.http, &server.config).unwrap();
            let base = manager::load_base_snapshot(&format!("webdav-{}", api.scope())).unwrap();
            assert_eq!(base.records.len(), library().playlists.len());
            server.finish().await;
        }
    }

    /// 名字已经写到远端、本机却收到错误，之后本机再改回旧名，或者别的设备再改名，都要以后改的为准
    #[tokio::test]
    async fn a_name_published_by_a_sync_that_reported_an_error_counts_as_synced() {
        for interference in [Interference::ReadBackFails, Interference::ResponseLost] {
            let (server, scope) = server_after_a_failed_rename(interference).await;
            let renamed = named("new", 200);
            if interference == Interference::ReadBackFails {
                let base = manager::load_base_snapshot(&scope).unwrap();
                let elsewhere = named("newest", 250);
                let merged = merge::three_way_merge(&renamed, &elsewhere, 100, &base);
                assert_eq!(names(&merged), ["newest"; 2]);
            }

            let renamed_back = named("old", 300);
            let completed =
                webdav_with_epoch_guard(&server.http, &server.config, &renamed_back, || Ok(()))
                    .await
                    .unwrap();
            assert!(completed.uploaded);
            assert_eq!(names(&completed.merged), ["old"; 2]);
            assert_eq!(names(&completed.remote.unwrap()), ["new"; 2]);
            server.finish().await;
        }
    }

    /// 服务器回了成功，清单却没有写成：远端还是旧名，不能拿它盖掉本机的新名字
    #[tokio::test]
    async fn a_name_that_was_only_accepted_by_the_server_is_uploaded_again() {
        let (server, _) = server_after_a_failed_rename(Interference::AcceptedButNotWritten).await;
        let renamed = named("new", 200);
        let completed = webdav_with_epoch_guard(&server.http, &server.config, &renamed, || Ok(()))
            .await
            .unwrap();
        assert!(completed.uploaded);
        assert_eq!(names(&completed.remote.unwrap()), ["old"; 2]);
        assert_eq!(names(&completed.merged), ["new"; 2]);
        server.finish().await;
    }

    #[tokio::test]
    async fn legacy_webdav_upgrade_stops_when_an_old_client_rewrites_the_source() {
        let server = legacy_server(false, Interference::LegacyAfterFirstRead).await;
        let challenge = server.challenge.clone();
        approval::approve_verified(&challenge, Some(&challenge)).unwrap();
        let error = match webdav_with_epoch_guard(&server.http, &server.config, &library(), || {
            Ok(())
        })
        .await
        {
            Ok(_) => panic!("a rewritten legacy source must not be migrated"),
            Err(error) => error.to_string(),
        };
        assert!(
            error.starts_with("SYNC_PROTOCOL_UPGRADE_REQUIRED:"),
            "{error}"
        );
        assert!(
            !error.contains(&challenge.fingerprint),
            "the new content needs its own confirmation: {error}"
        );
        assert!(
            approval::require(&challenge).is_err(),
            "the earlier confirmation no longer counts"
        );
        let served = server.finish().await;
        assert!(served
            .requests
            .iter()
            .all(|request| !request.starts_with(b"PUT ")));
        assert!(!served.files.contains_key(archive::MANIFEST_FILE));
    }

    #[tokio::test]
    async fn a_backup_that_an_old_client_writes_during_the_first_upload_is_not_bypassed() {
        let server = webdav_server(false, Interference::LegacyDuringUpload, BTreeMap::new()).await;
        let error = match webdav_with_epoch_guard(&server.http, &server.config, &library(), || {
            Ok(())
        })
        .await
        {
            Ok(_) => panic!("the old client's backup must be merged first"),
            Err(error) => error.to_string(),
        };
        assert!(
            error.starts_with("SYNC_PROTOCOL_UPGRADE_REQUIRED:"),
            "{error}"
        );
        let served = server.finish().await;
        assert!(served.files.contains_key(LEGACY_FILE));
        assert!(!served.files.contains_key(archive::MANIFEST_FILE));
    }

    #[tokio::test]
    async fn legacy_webdav_upgrade_with_finite_lease_publishes_and_validates_complete_archive() {
        let server = legacy_server(true, Interference::Never).await;
        let challenge = server.challenge.clone();
        approval::approve_verified(&challenge, Some(&challenge)).unwrap();
        let completed =
            webdav_with_epoch_guard(&server.http, &server.config, &library(), || Ok(()))
                .await
                .unwrap();
        assert!(completed.uploaded);
        assert!(completed.remote.is_some());
        let served = server.finish().await;
        let published = &served.files[archive::MANIFEST_FILE];
        assert_eq!(completed.version, archive::digest(published));
        let loaded = archive::load(published, |path| {
            std::future::ready(
                served
                    .files
                    .get(&path)
                    .cloned()
                    .ok_or_else(|| AppError::Other("fixture closure missing".into())),
            )
        })
        .await
        .unwrap();
        assert_eq!(loaded.protocol, 5);
        assert!(loaded
            .paths
            .iter()
            .all(|path| served.files.contains_key(path)));
        let puts: Vec<_> = served
            .requests
            .iter()
            .filter(|request| request.starts_with(b"PUT "))
            .collect();
        assert!(!puts.is_empty());
        for request in puts {
            let header = String::from_utf8_lossy(request).to_ascii_lowercase();
            assert!(header.contains("if: <http://"));
            assert!(header.contains("(<12345>)"));
            assert!(header.contains("if-none-match: *\r\n"));
        }
        assert!(served.requests.last().unwrap().starts_with(b"UNLOCK "));
        assert!(approval::require(&challenge).is_err());
    }

    const CANDIDATES: &str = "_legacyLyricCandidates";

    /// Android 写出的 V5 归档，带有两条旧歌词候选
    fn android_v5_files() -> BTreeMap<String, Vec<u8>> {
        let directory =
            std::path::Path::new(env!("NERI_CORE_DIR")).join("fixtures/sync/v5-android");
        std::fs::read_dir(directory)
            .unwrap()
            .map(|entry| entry.unwrap())
            .map(|entry| {
                (
                    entry.file_name().into_string().unwrap(),
                    std::fs::read(entry.path()).unwrap(),
                )
            })
            .collect()
    }

    async fn load_files(files: &BTreeMap<String, Vec<u8>>) -> LoadedArchive {
        archive::load(&files[archive::MANIFEST_FILE], |path| {
            std::future::ready(
                files
                    .get(&path)
                    .cloned()
                    .ok_or_else(|| AppError::Other("fixture closure missing".into())),
            )
        })
        .await
        .unwrap()
    }

    async fn load_prepared(prepared: PreparedArchive) -> LoadedArchive {
        let mut files = prepared.objects;
        files.insert(archive::MANIFEST_FILE.into(), prepared.content);
        load_files(&files).await
    }

    fn named_playlist(name: &str, songs: Vec<SyncSong>) -> SyncPlaylist {
        SyncPlaylist {
            id: "99".into(),
            name: name.into(),
            songs,
            created_at: 5,
            modified_at: 6,
            is_deleted: false,
            song_order_version: 0,
        }
    }

    /// 两台设备各改了一个名字：云端留着先到的，本机留着自己的，谁都不会悄悄丢掉，等用户改其中一个
    #[tokio::test]
    async fn two_new_names_stay_apart_until_one_side_is_renamed() {
        let synced = SyncBase {
            records: serde_json::from_value(serde_json::json!({"99": {"name": "old"}})).unwrap(),
            ..Default::default()
        };
        let library = |name: &str, songs| SyncData {
            playlists: vec![named_playlist(name, songs)],
            ..Default::default()
        };
        let song = SyncSong {
            id: "1".into(),
            name: "song".into(),
            added_at: 6,
            ..Default::default()
        };
        for (here, there) in [("first", "second"), ("second", "first")] {
            let published = archive::prepare(&library(there, Vec::new()), None, None).unwrap();
            let remote = snapshot_of(published).await;
            let local = library(here, vec![song.clone()]);
            let planned = plan(&local, Some(&remote), 1, &synced).await.unwrap();
            assert_eq!(planned.merged.playlists[0].name, here);
            let uploaded = snapshot_of(planned.upload.unwrap()).await;
            assert_eq!(uploaded.data.playlists[0].name, there);
            assert_eq!(uploaded.data.playlists[0].songs.len(), 1);
        }
    }

    /// 回归：系统歌单在两台设备上叫不同的名字，每台都要把它改回自己的，没有改动也一直轮流上传
    #[tokio::test]
    async fn a_system_playlist_keeps_its_cloud_name_and_its_own_name_here() {
        let song = SyncSong {
            id: "1".into(),
            name: "song".into(),
            added_at: 6,
            sync_metadata_version: 1,
            ..Default::default()
        };
        let library = |name: &str, songs| SyncData {
            playlists: vec![SyncPlaylist {
                id: "-1001".into(),
                song_order_version: 1,
                ..named_playlist(name, songs)
            }],
            ..Default::default()
        };
        let base = SyncBase::default();
        for (here, there) in [
            ("我喜欢的音乐", "Liked Songs"),
            ("Liked Songs", "我喜欢的音乐"),
        ] {
            let published = archive::prepare(&library(there, vec![song.clone()]), None, None);
            let remote = snapshot_of(published.unwrap()).await;
            let same = plan(&library(here, vec![song.clone()]), Some(&remote), 9, &base)
                .await
                .unwrap();
            assert!(same.upload.is_none(), "a different name is not a change");
            assert_eq!(same.merged.playlists[0].name, here);
            assert!(same.pending_renames.is_empty());

            let mut second = song.clone();
            second.id = "2".into();
            second.added_at = 10;
            let mut local = library(here, vec![second, song.clone()]);
            local.playlists[0].modified_at = 10;
            let planned = plan(&local, Some(&remote), 9, &base).await.unwrap();
            assert_eq!(planned.merged.playlists[0].name, here);
            let uploaded = snapshot_of(planned.upload.unwrap()).await;
            assert_eq!(uploaded.data.playlists[0].name, there);
            assert_eq!(uploaded.data.playlists[0].songs.len(), 2);
        }
    }

    /// 旧版写出的归档里有本机路径：移出本地歌曲的记录、听过的本地歌曲、本地歌曲的歌词
    fn with_leaked_paths(data: &SyncData) -> SyncData {
        let path = "/Users/me/Music/secret.flac";
        let id = format!("local:{path}");
        let mut value = serde_json::to_value(data).unwrap();
        value["playlistSongDeletions"] = serde_json::json!([{
            "playlistId": 99, "songId": 0, "album": "Album", "mediaUri": id, "deletedAt": 5,
            "deviceId": "old", "removedMembershipTokens": [{"deviceId": "old", "counter": 1}],
        }]);
        let stats = serde_json::json!([{
            "identityKey": format!("0|Album|{id}"), "name": "secret", "mediaUri": path, "id": 0,
            "totalListenMs": 5, "playCount": 1, "lastPlayedAt": 9, "firstPlayedAt": 9,
            "dayStartAt": 1,
        }]);
        value["playbackStats"] = stats.clone();
        value["playbackStatBuckets"] = stats;
        value["lyricOverrides"] = serde_json::json!([{
            "id": 0, "album": "Album", "mediaUri": id, "matchedLyric": "词",
            "lyricSyncRevision": 3, "lyricSyncEdited": true,
        }]);
        serde_json::from_value(value).unwrap()
    }

    /// 云端已有的路径不单独触发上传：旧版会写回去，两个版本就会一直轮流上传；下次真的有改动时一起去掉
    #[tokio::test]
    async fn local_paths_in_the_cloud_are_dropped_by_the_next_real_change() {
        let library = |name: &str| SyncData {
            playlists: vec![SyncPlaylist {
                song_order_version: 1,
                ..named_playlist(name, Vec::new())
            }],
            ..Default::default()
        };
        let old = with_leaked_paths(&library("Mix"));
        let published = load_prepared(archive::prepare(&old, None, None).unwrap()).await;
        assert!(serde_json::to_string(&published.data)
            .unwrap()
            .contains("secret.flac"));
        let remote = Snapshot::archived(published, "github", "target", b"");

        let base = SyncBase::default();
        let settled = plan(&library("Mix"), Some(&remote), 1, &base)
            .await
            .unwrap();
        assert!(settled.upload.is_none());
        assert!(!serde_json::to_string(&settled.merged)
            .unwrap()
            .contains("secret"));

        let mut renamed = library("Mix");
        renamed.playlists[0].name = "Renamed".into();
        renamed.playlists[0].modified_at = 100;
        let planned = plan(&renamed, Some(&remote), 50, &base).await.unwrap();
        let uploaded = load_prepared(planned.upload.unwrap()).await.data;
        assert_eq!(uploaded.playlists[0].name, "Renamed");
        assert!(!serde_json::to_string(&uploaded).unwrap().contains("secret"));
    }

    /// 回归：本机的封面传不上去，上传成功以后本机收藏的歌单也没了封面
    #[tokio::test]
    async fn an_upload_keeps_the_local_cover_of_a_saved_playlist() {
        for cover in ["D:\\Pictures\\cover.jpg", "http://127.0.0.1:4000/cover"] {
            let library = SyncData {
                favorite_playlists: vec![serde_json::from_value(serde_json::json!({
                    "id": "7", "name": "Saved", "source": "netease", "coverUrl": cover,
                    "addedTime": 5, "modifiedAt": 5,
                }))
                .unwrap()],
                ..Default::default()
            };
            let planned = plan(&library, None, 0, &SyncBase::default()).await.unwrap();
            assert_eq!(planned.merged.favorite_playlists[0].cover_url, cover);
            let uploaded = load_prepared(planned.upload.unwrap()).await.data;
            assert_eq!(uploaded.favorite_playlists[0].cover_url, "");
        }
    }

    /// 更新应用之后，V4 远端也要先确认每台设备都已更新：确认前不合并也不上传，确认后整份改写成 V5
    #[tokio::test]
    async fn a_v4_remote_blocks_sync_until_every_device_is_confirmed() {
        let target = uuid::Uuid::new_v4().to_string();
        let local = SyncData {
            playlists: vec![named_playlist("本机歌单", Vec::new())],
            ..Default::default()
        };
        let remote_of = |data: &SyncData| {
            let archived = archive::v4::prepare(data, None).unwrap();
            let target = target.clone();
            async move {
                let content = archived.content.clone();
                Snapshot::archived(load_prepared(archived).await, "github", &target, &content)
            }
        };
        let remote = remote_of(&SyncData::default()).await;
        let challenge = remote.challenge.clone().unwrap();
        assert_eq!(
            (challenge.source_protocol, challenge.target_protocol),
            (4, 5)
        );
        let error = match plan(&local, Some(&remote), 0, &SyncBase::default()).await {
            Ok(_) => panic!("an unconfirmed upgrade must stop the sync"),
            Err(error) => error.to_string(),
        };
        assert!(
            error.starts_with("SYNC_PROTOCOL_UPGRADE_REQUIRED:"),
            "{error}"
        );

        approval::approve_verified(&challenge, Some(&challenge)).unwrap();
        // 确认之后旧版设备又写了一次，说明并非每台设备都已更新，要重新确认
        let rewritten = remote_of(&local).await;
        assert!(plan(&local, Some(&rewritten), 0, &SyncBase::default())
            .await
            .is_err());
        assert!(
            plan(&local, Some(&remote), 0, &SyncBase::default())
                .await
                .is_err(),
            "the confirmation is gone once an older device has written again"
        );
        approval::approve_verified(&challenge, Some(&challenge)).unwrap();

        // 内容没有变化也要改写，之后远端已经是 V5，不再询问也不再上传
        let planned = plan(&remote.data, Some(&remote), 0, &SyncBase::default())
            .await
            .unwrap();
        let upgraded = snapshot_of(planned.upload.unwrap()).await;
        assert_eq!(upgraded.protocol, 5);
        assert!(upgraded.challenge.is_none());
        let idle = plan(&planned.merged, Some(&upgraded), 0, &SyncBase::default())
            .await
            .unwrap();
        assert!(idle.upload.is_none());
        approval::consume("github", &target).unwrap();
    }

    /// 歌单和里面那首歌都叫这个名字
    fn named(name: &str, modified_at: i64) -> SyncData {
        let mut data = library();
        data.playlists[0].name = name.into();
        data.playlists[0].songs = vec![SyncSong {
            id: "1".into(),
            name: "song".into(),
            added_at: 1,
            custom_name: Some(name.into()),
            sync_metadata_version: crate::sync::models::CURRENT_SYNC_METADATA_VERSION,
            ..Default::default()
        }];
        data.playlists[0].modified_at = modified_at;
        data
    }

    fn names(data: &SyncData) -> [&str; 2] {
        let playlist = &data.playlists[0];
        [
            &playlist.name,
            playlist.songs[0].custom_name.as_deref().unwrap(),
        ]
    }

    /// 两边原来都叫 old，本机在 200 改成 new，上传时服务器出错
    async fn server_after_a_failed_rename(interference: Interference) -> (LegacyServer, String) {
        let old = named("old", 50);
        let prepared = archive::prepare(&old, None, None).unwrap();
        let mut files: BTreeMap<_, _> = prepared.objects.into_iter().collect();
        files.insert(archive::MANIFEST_FILE.into(), prepared.content);
        let mut server = webdav_server(false, interference, files).await;
        server.config.last_sync_time = 100;
        let api = WebDavArchiveClient::new(&server.http, &server.config).unwrap();
        let scope = format!("webdav-{}", api.scope());
        crate::db::user_db()
            .unwrap()
            .write(|transaction| {
                crate::sync::storage::save_base_snapshot(
                    transaction,
                    &old,
                    &Default::default(),
                    &scope,
                )
            })
            .unwrap();
        let renamed = named("new", 200);
        let failed =
            webdav_with_epoch_guard(&server.http, &server.config, &renamed, || Ok(())).await;
        assert!(failed.is_err());
        (server, scope)
    }

    fn library() -> SyncData {
        SyncData {
            playlists: vec![named_playlist("曲库", Vec::new())],
            ..Default::default()
        }
    }

    async fn snapshot_of(prepared: PreparedArchive) -> Snapshot {
        let content = prepared.content.clone();
        Snapshot::archived(load_prepared(prepared).await, "github", "target", &content)
    }

    /// 反复同步到不再需要上传；旧元数据的规整要占用头几轮
    async fn settle(mut local: SyncData, mut remote: Snapshot) -> (SyncData, Snapshot) {
        for _ in 0..5 {
            let planned = plan(&local, Some(&remote), 0, &SyncBase::default())
                .await
                .unwrap();
            local = planned.merged;
            match planned.upload {
                Some(prepared) => remote = snapshot_of(prepared).await,
                None => return (local, remote),
            }
        }
        panic!("repeated syncs must stop uploading");
    }

    /// 第一次写成 V5 时旧歌词来源还没有定稿，本机独有的候选要一起写进去，别的设备才读得到
    #[tokio::test]
    async fn the_first_v5_publication_takes_over_local_only_candidates() {
        let target = uuid::Uuid::new_v4().to_string();
        let candidate = |id: &str, lyric: &str| SyncSong {
            id: id.into(),
            album: "netease".into(),
            matched_lyric: Some(lyric.into()),
            ..Default::default()
        };
        let holding = |song: SyncSong| SyncData {
            extensions: serde_json::Map::from_iter([(
                CANDIDATES.into(),
                serde_json::json!([song]),
            )]),
            ..Default::default()
        };
        let archived =
            archive::v4::prepare(&holding(candidate("1", "云端的旧歌词")), None).unwrap();
        let content = archived.content.clone();
        let remote = Snapshot::archived(load_prepared(archived).await, "github", &target, &content);
        let challenge = remote.challenge.clone().unwrap();
        approval::approve_verified(&challenge, Some(&challenge)).unwrap();
        let local = holding(candidate("2", "只有本机有的旧歌词"));
        let planned = plan(&local, Some(&remote), 0, &SyncBase::default())
            .await
            .unwrap();
        let published = snapshot_of(planned.upload.unwrap()).await;
        let mut lyrics: Vec<_> = published.data.extensions[CANDIDATES]
            .as_array()
            .unwrap()
            .iter()
            .map(|song| song["matchedLyric"].as_str().unwrap())
            .collect();
        lyrics.sort_unstable();
        assert_eq!(lyrics, ["云端的旧歌词", "只有本机有的旧歌词"]);
        approval::consume("github", &target).unwrap();
    }

    /// V5 的旧歌词来源不可变，本机独有的候选只留在本地，不能让每一轮都重新上传
    #[tokio::test]
    async fn local_only_candidates_stay_local_beside_a_v5_remote() {
        let files = android_v5_files();
        let android = load_files(&files).await;
        let remote = Snapshot::archived(android, "github", "target", &[]);
        assert!(remote.challenge.is_none());
        let desktop = || SyncData {
            playlists: vec![named_playlist("桌面歌单", Vec::new())],
            ..Default::default()
        };
        let (mut local, remote) = settle(desktop(), remote).await;
        assert_eq!(remote.protocol, 5);

        let kept = SyncSong {
            id: "88".into(),
            album: "netease".into(),
            matched_lyric: Some("只有本机有的旧歌词".into()),
            ..Default::default()
        };
        local.extensions[CANDIDATES]
            .as_array_mut()
            .unwrap()
            .push(serde_json::json!(kept));
        let candidates = |data: &SyncData| data.extensions[CANDIDATES].as_array().unwrap().len();
        let idle = plan(&local, Some(&remote), 0, &SyncBase::default())
            .await
            .unwrap();
        assert!(idle.upload.is_none());
        assert_eq!(candidates(&idle.merged), 3);

        let last_sync_time = local.playlists[0].modified_at;
        local.playlists[0].name = "改名后的歌单".into();
        local.playlists[0].modified_at += 1;
        let changed = plan(&local, Some(&remote), last_sync_time, &SyncBase::default())
            .await
            .unwrap();
        assert_eq!(candidates(&changed.merged), 3);
        let published = snapshot_of(changed.upload.unwrap()).await;
        assert_eq!(published.protocol, 5);
        assert_eq!(
            published.data.extensions[CANDIDATES],
            remote.data.extensions[CANDIDATES]
        );
    }

    /// 回归：旧歌词里写着本机路径的 V5 归档，之后每次发布都沿用那一份，路径一直留在云端
    #[tokio::test]
    async fn publishing_rewrites_an_archive_that_names_local_files() {
        let old = |id: &str| SyncSong {
            id: id.into(),
            album: "netease".into(),
            matched_lyric: Some(format!("歌词 {id}")),
            ..Default::default()
        };
        let data = SyncData {
            playlists: vec![named_playlist("歌单", Vec::new())],
            extensions: serde_json::Map::from_iter([(
                CANDIDATES.into(),
                serde_json::json!([old("1"), old("2")]),
            )]),
            ..Default::default()
        };
        let clean = load_prepared(archive::prepare(&data, None, None).unwrap()).await;
        let clean = Snapshot::archived(clean, "github", "target", &[]);
        let (mut local, settled) = settle(data, clean).await;
        let mut leaking = settled.data;
        leaking.extensions[CANDIDATES][0]["mediaUri"] = "content://media/secret".into();
        let loaded = load_prepared(archive::prepare(&leaking, None, None).unwrap()).await;
        assert!(loaded.data.mentions_local_files());
        let remote = Snapshot::archived(loaded, "github", "target", &[]);

        let idle = plan(&local, Some(&remote), 0, &SyncBase::default())
            .await
            .unwrap();
        assert!(
            idle.upload.is_none(),
            "a path alone does not start an upload"
        );

        let last_sync_time = local.playlists[0].modified_at;
        local.playlists[0].name = "改名后的歌单".into();
        local.playlists[0].modified_at += 1;
        let changed = plan(&local, Some(&remote), last_sync_time, &SyncBase::default())
            .await
            .unwrap();
        let published = load_prepared(changed.upload.unwrap()).await;
        assert_eq!(published.protocol, PROTOCOL);
        assert!(!published.data.mentions_local_files());
        assert_eq!(
            published.data.extensions[CANDIDATES]
                .as_array()
                .unwrap()
                .len(),
            2
        );
    }

    #[tokio::test]
    async fn an_android_v5_backup_on_webdav_is_merged_and_then_left_alone() {
        let files = android_v5_files();
        let original = load_files(&files).await.data;
        let server = webdav_server(true, Interference::Never, files).await;
        let mut manifests = HashSet::new();
        let local = SyncData {
            playlists: vec![named_playlist("桌面歌单", Vec::new())],
            ..Default::default()
        };
        let sync = |local: SyncData| {
            let (http, config) = (&server.http, &server.config);
            async move {
                webdav_with_epoch_guard(http, config, &local, || Ok(()))
                    .await
                    .unwrap()
            }
        };
        let mut latest = sync(local).await;
        assert!(latest.uploaded);
        while latest.uploaded {
            assert!(manifests.len() < 5, "repeated syncs must stop uploading");
            manifests.insert(latest.version.clone());
            latest = sync(latest.merged).await;
        }
        assert!(manifests.contains(&latest.version));

        let published = load_files(&server.finish().await.files).await;
        assert_eq!(published.protocol, 5);
        assert_eq!(published.data.playlists.len(), 2);
        assert_eq!(
            published.data.extensions[CANDIDATES],
            original.extensions[CANDIDATES]
        );
    }

    #[test]
    fn github_upgrade_permission_is_bound_to_credentials_without_exposing_them() {
        let mut config = GitHubSyncConfig {
            owner: uuid::Uuid::new_v4().to_string(),
            repo: "backup".into(),
            token: "fixture-first-credential".into(),
            ..Default::default()
        };
        let head = GitHubHead {
            branch: "main".into(),
            sha: "head".into(),
            repository_id: "repository".into(),
        };
        let original =
            SyncProtocolUpgrade::new("github", github_target(&config, &head), b"backup", 0);
        assert!(!original.target.contains(&config.token));
        approval::approve_verified(&original, Some(&original)).unwrap();
        config.token = "fixture-replaced-credential".into();
        let changed =
            SyncProtocolUpgrade::new("github", github_target(&config, &head), b"backup", 0);
        assert!(approval::require(&changed).is_err());
        assert!(approval::approve_verified(&original, Some(&changed)).is_err());
        approval::consume("github", &original.target).unwrap();
    }
}
