use std::collections::{HashMap, HashSet};

use super::archive::{
    self,
    approval::{self, SyncProtocolUpgrade},
    LoadedArchive, PreparedArchive, RemoteArchive,
};
use super::github_api::{GitHubApiClient, GitHubArchiveProof, GitHubHead};
use super::models::{GitHubSyncConfig, SyncData, WebDavSyncConfig};
use super::webdav_archive::{self, Lease, RemoteFile, WebDavArchiveClient};
use super::{manager, merge, serializer};
use neri_common::error::{AppError, AppResult};

const RETRIES: usize = 3;
const LEGACY_BYTES: usize = 12 * 1024 * 1024;

struct Snapshot {
    data: SyncData,
    paths: HashSet<String>,
    /// 远端内容的协议，0 表示旧版单文件备份
    protocol: u8,
    /// 归档清单写在旧文件名下，内容没有变化也要发布到正式的清单文件名
    misplaced: bool,
    /// 改写成更高协议前需要的确认，按目标协议各一份
    upgrades: Vec<SyncProtocolUpgrade>,
    /// 远端的 V5 归档，再次发布只写相对它的改动
    archive: Option<RemoteArchive>,
    github_proof: Option<GitHubArchiveProof>,
}

impl Snapshot {
    fn archived(loaded: LoadedArchive, backend: &str, target: &str, content: &[u8]) -> Self {
        Self {
            upgrades: SyncProtocolUpgrade::candidates(backend, target, content, loaded.protocol),
            data: loaded.data,
            paths: loaded.paths,
            protocol: loaded.protocol,
            misplaced: false,
            archive: loaded.remote,
            github_proof: None,
        }
    }

    fn upgrade(&self, protocol: u8) -> Option<&SyncProtocolUpgrade> {
        self.upgrades
            .iter()
            .find(|upgrade| upgrade.target_protocol == protocol)
    }
}

pub struct Completed {
    pub merged: SyncData,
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
        data: serializer::deserialize(content)?,
        paths: HashSet::new(),
        protocol: 0,
        misplaced: false,
        upgrades: SyncProtocolUpgrade::candidates(backend, target, content, 0),
        archive: None,
        github_proof: None,
    })
}

async fn webdav_snapshot(
    api: &WebDavArchiveClient,
    lease: Option<&Lease>,
) -> AppResult<(Option<RemoteFile>, Option<Snapshot>)> {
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
        return Ok((Some(file), Some(snapshot)));
    }
    if let Some(file) = api.get("neriplayer-sync.json", lease, LEGACY_BYTES).await? {
        let snapshot = legacy_snapshot("webdav", &api.target(), &file.content, |path| async move {
            api.get(&path, lease, archive::MAX_OBJECT_BYTES)
                .await?
                .map(|file| file.content)
                .ok_or_else(|| {
                    AppError::Other("WebDAV archive closure has a missing object".into())
                })
        })
        .await?;
        return Ok((None, Some(snapshot)));
    }
    Ok((None, None))
}

pub async fn inspect_github_upgrade(
    http: &reqwest::Client,
    config: &GitHubSyncConfig,
    protocol: u8,
) -> AppResult<SyncProtocolUpgrade> {
    let api = GitHubApiClient::new(http, &config.token);
    let head = api.get_repository_head(&config.owner, &config.repo).await?;
    github_snapshot(&api, config, &head)
        .await?
        .and_then(|snapshot| snapshot.upgrade(protocol).cloned())
        .ok_or_else(|| {
            AppError::Other("Current GitHub target does not require a protocol upgrade".into())
        })
}

pub async fn inspect_webdav_upgrade(
    http: &reqwest::Client,
    config: &WebDavSyncConfig,
    protocol: u8,
) -> AppResult<SyncProtocolUpgrade> {
    let api = WebDavArchiveClient::new(http, config)?;
    webdav_snapshot(&api, None)
        .await?
        .1
        .and_then(|snapshot| snapshot.upgrade(protocol).cloned())
        .ok_or_else(|| {
            AppError::Other("Current WebDAV target does not require a protocol upgrade".into())
        })
}

/// 一轮同步的合并结果，以及内容有变化时已经编码好的归档
struct Plan {
    merged: SyncData,
    upload: Option<PreparedArchive>,
}

async fn plan(
    local: &SyncData,
    snapshot: Option<&Snapshot>,
    last_sync_time: i64,
    base: &HashMap<String, HashSet<String>>,
) -> AppResult<Plan> {
    let merged = snapshot
        .map(|snapshot| merge::three_way_merge(local, &snapshot.data, last_sync_time, base))
        .unwrap_or_else(|| local.normalized_for_sync());
    // 只在本机有效的封面不上传（对齐 Android），是否有变化也按上传副本判断，免得每轮都重传
    let mut shareable = merged.with_shareable_covers();
    let remote = snapshot.and_then(|snapshot| snapshot.archive.as_ref());
    let published = snapshot.filter(|_| remote.is_some());
    if let Some(snapshot) = published {
        archive::replace_legacy_candidates(&mut shareable, &snapshot.data);
    }
    // 用户已经确认每台设备都能读 V5，内容没有变化也改写过去
    let expand = match snapshot.and_then(|snapshot| snapshot.upgrade(5)) {
        Some(upgrade) => approval::granted(upgrade)?,
        None => false,
    };
    let upload = snapshot.is_none_or(|snapshot| {
        snapshot.misplaced
            || snapshot.protocol < 4
            || expand
            || merge::has_data_changed(&snapshot.data, &shareable)
    });
    if !upload {
        return Ok(Plan {
            merged,
            upload: None,
        });
    }
    let draft = archive::draft(&shareable, remote, expand)?;
    // 编码之后才知道要写哪个协议，确认只问一次，问的就是实际要写的那个；未获许可时远端保持原样
    if let Some(upgrade) = snapshot.and_then(|snapshot| snapshot.upgrade(draft.protocol())) {
        approval::require(upgrade)?;
    }
    let prepared = draft.prepare(Some(uuid::Uuid::new_v4().to_string()))?;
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
    Ok(Plan {
        merged: checked,
        upload: Some(prepared),
    })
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
        let scope = format!("github-{}", archive::digest(target.as_bytes()));
        let base = manager::load_base_snapshot(&scope)?;
        let Plan { merged, upload } =
            plan(local, snapshot.as_ref(), config.last_sync_time, &base).await?;
        let Some(prepared) = upload else {
            return Ok(Completed {
                merged,
                remote: snapshot.map(|snapshot| snapshot.data),
                version: head.sha,
                scope,
                uploaded: false,
            });
        };
        manager::ensure_local_playlist_epoch(epoch)?;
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
                approval::consume("github", &target)?;
                return Ok(Completed {
                    merged,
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
            let (observed, snapshot) = webdav_snapshot(&api, lease.as_ref()).await?;
            // 拿不到锁的服务器也能迁移旧单文件（对齐 Android）：清单以 If-None-Match: * 只创建不覆盖，
            // 发布前再核对一次旧文件；旧客户端之后的写入由"所有设备已更新"确认兜底
            let Plan { merged, upload } =
                plan(local, snapshot.as_ref(), config.last_sync_time, &base).await?;
            let verified = snapshot
                .as_ref()
                .map(|snapshot| snapshot.paths.clone())
                .unwrap_or_default();
            let Some(prepared) = upload else {
                return Ok((
                    Completed {
                        merged,
                        remote: snapshot.map(|snapshot| snapshot.data),
                        version: observed.as_ref().unwrap().fingerprint.clone(),
                        scope: scope.clone(),
                        uploaded: false,
                    },
                    observed.unwrap(),
                    verified,
                    HashSet::new(),
                ));
            };
            ensure_epoch()?;
            // 旧单文件仍是迁移依据，发布前确认它没有被旧客户端改写
            if snapshot
                .as_ref()
                .is_some_and(|snapshot| snapshot.protocol == 0)
            {
                let legacy = api
                    .get("neriplayer-sync.json", lease.as_ref(), LEGACY_BYTES)
                    .await?
                    .ok_or_else(|| {
                        AppError::Other("Legacy WebDAV source disappeared during upgrade".into())
                    })?;
                let current = SyncProtocolUpgrade::new("webdav", api.target(), &legacy.content, 0);
                if snapshot
                    .as_ref()
                    .and_then(|snapshot| snapshot.upgrade(current.target_protocol))
                    != Some(&current)
                {
                    return Err(AppError::Other(
                        "Legacy WebDAV source changed; refresh upgrade confirmation".into(),
                    ));
                }
            }
            match api
                .put_archive(&prepared, observed.as_ref(), &verified, lease.as_ref())
                .await
            {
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
                            remote: snapshot.map(|snapshot| snapshot.data),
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
    if completed.uploaded {
        approval::consume("webdav", &api.target())?;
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
            let prepared = archive::prepare(&SyncData::default(), None).unwrap();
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

    /// 只有旧版单文件的 WebDAV 目录；`rewrite_legacy` 模拟旧客户端在首次读取之后改写了它
    async fn legacy_server(finite_lease: bool, rewrite_legacy: bool) -> LegacyServer {
        let legacy = serde_json::to_vec(&SyncData::default()).unwrap();
        let files = BTreeMap::from([("neriplayer-sync.json".to_string(), legacy)]);
        webdav_server(finite_lease, rewrite_legacy, files).await
    }

    async fn webdav_server(
        finite_lease: bool,
        rewrite_legacy: bool,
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
        let legacy = files.get("neriplayer-sync.json").cloned();
        let challenge =
            SyncProtocolUpgrade::new("webdav", api.target(), &legacy.unwrap_or_default(), 0);
        let (shutdown, mut stopped) = tokio::sync::oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            let mut requests = Vec::new();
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
                    "PUT" => {
                        files.insert(path.to_string(), request[end..].to_vec());
                        ("201 Created", "", Vec::new())
                    }
                    "UNLOCK" => ("204 No Content", "", Vec::new()),
                    "PROPFIND" => ("207 Multi-Status", "", COLLECTION.to_vec()),
                    _ => panic!("unexpected fixture method {method}"),
                };
                let rewrites_source =
                    rewrite_legacy && method == "GET" && path == "neriplayer-sync.json";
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
                        "neriplayer-sync.json".to_string(),
                        b"{\"rewritten\":true}".to_vec(),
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
        let prepared = archive::prepare(&SyncData::default(), None).unwrap();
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
        assert_eq!(snapshot.protocol, 4);
        assert!(
            snapshot.upgrade(4).is_none(),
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
                .upgrade(4)
                .map(|challenge| challenge.source_protocol),
            Some(0)
        );
    }

    #[tokio::test]
    async fn legacy_webdav_upgrade_without_collection_lease_publishes_create_only() {
        let server = legacy_server(false, false).await;
        let challenge = server.challenge.clone();
        approval::approve_verified(&challenge, &challenge).unwrap();
        let completed = webdav_with_epoch_guard(
            &server.http,
            &server.config,
            &SyncData::default(),
            || Ok(()),
        )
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

    #[tokio::test]
    async fn legacy_webdav_upgrade_stops_when_an_old_client_rewrites_the_source() {
        let server = legacy_server(false, true).await;
        let challenge = server.challenge.clone();
        approval::approve_verified(&challenge, &challenge).unwrap();
        let error = match webdav_with_epoch_guard(
            &server.http,
            &server.config,
            &SyncData::default(),
            || Ok(()),
        )
        .await
        {
            Ok(_) => panic!("a rewritten legacy source must not be migrated"),
            Err(error) => error,
        };
        assert!(
            error.to_string().contains("Legacy WebDAV source changed"),
            "{error}"
        );
        let served = server.finish().await;
        assert!(served
            .requests
            .iter()
            .all(|request| !request.starts_with(b"PUT ")));
        assert!(!served.files.contains_key(archive::MANIFEST_FILE));
        approval::consume("webdav", &challenge.target).unwrap();
    }

    #[tokio::test]
    async fn legacy_webdav_upgrade_with_finite_lease_publishes_and_validates_complete_archive() {
        let server = legacy_server(true, false).await;
        let challenge = server.challenge.clone();
        approval::approve_verified(&challenge, &challenge).unwrap();
        let completed = webdav_with_epoch_guard(
            &server.http,
            &server.config,
            &SyncData::default(),
            || Ok(()),
        )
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
        assert_eq!(loaded.protocol, 4);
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
        let directory = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("src/sync/archive/fixtures/v5-android");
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

    /// 正文不多，但每首歌把同一份歌词存了六遍，展开后超过 V4 的总量
    fn oversized_library() -> SyncData {
        let songs = (1..=3)
            .map(|index| {
                let lyric = Some(format!("{index} la").repeat(480_000));
                SyncSong {
                    id: index.to_string(),
                    album: "netease".into(),
                    matched_lyric: lyric.clone(),
                    matched_translated_lyric: lyric.clone(),
                    matched_romanized_lyric: lyric.clone(),
                    original_lyric: lyric.clone(),
                    original_translated_lyric: lyric.clone(),
                    original_romanized_lyric: lyric,
                    lyric_sync_revision: 100,
                    lyric_sync_edited: Some(true),
                    ..Default::default()
                }
            })
            .collect();
        SyncData {
            playlists: vec![named_playlist("大曲库", songs)],
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn confirming_the_v4_migration_never_allows_writing_v5() {
        let target = uuid::Uuid::new_v4().to_string();
        let archived = archive::draft(&SyncData::default(), None, false)
            .unwrap()
            .prepare(None)
            .unwrap();
        let content = archived.content.clone();
        let mut remote =
            Snapshot::archived(load_prepared(archived).await, "webdav", &target, &content);
        remote.protocol = 3;
        remote.upgrades = SyncProtocolUpgrade::candidates("webdav", &target, &content, 3);
        let local = oversized_library();
        let migration = remote.upgrade(4).unwrap().clone();
        approval::approve_verified(&migration, &migration).unwrap();

        let error = match plan(&local, Some(&remote), 0, &HashMap::new()).await {
            Ok(_) => panic!("writing V5 needs its own confirmation"),
            Err(error) => error.to_string(),
        };
        assert!(error.contains("\"targetProtocol\":5"), "{error}");

        let expansion = remote.upgrade(5).unwrap().clone();
        approval::approve_verified(&expansion, &expansion).unwrap();
        let planned = plan(&local, Some(&remote), 0, &HashMap::new())
            .await
            .unwrap();
        let restored = load_prepared(planned.upload.unwrap()).await;
        assert_eq!(restored.protocol, 5);
        let lyrics = |data: &SyncData| {
            let songs = data.playlists[0].songs.iter();
            songs
                .map(|song| (song.id.clone(), song.matched_lyric.clone()))
                .collect::<BTreeMap<_, _>>()
        };
        assert!(lyrics(&restored.data) == lyrics(&local));
        approval::consume("webdav", &target).unwrap();
    }

    #[tokio::test]
    async fn a_library_that_fits_stays_on_v4_without_asking() {
        let archived = archive::draft(&SyncData::default(), None, false)
            .unwrap()
            .prepare(None)
            .unwrap();
        let content = archived.content.clone();
        let remote =
            Snapshot::archived(load_prepared(archived).await, "github", "target", &content);
        let local = SyncData {
            playlists: vec![named_playlist("小曲库", Vec::new())],
            ..Default::default()
        };
        let planned = plan(&local, Some(&remote), 0, &HashMap::new())
            .await
            .unwrap();
        assert_eq!(load_prepared(planned.upload.unwrap()).await.protocol, 4);
    }

    /// 用户确认过每台设备都能读 V5，曲库放得下、内容也没有变化，仍然改写过去
    #[tokio::test]
    async fn a_confirmed_upgrade_moves_a_fitting_library_to_v5() {
        let target = uuid::Uuid::new_v4().to_string();
        let archived = archive::draft(&SyncData::default(), None, false)
            .unwrap()
            .prepare(None)
            .unwrap();
        let content = archived.content.clone();
        let remote = Snapshot::archived(load_prepared(archived).await, "github", &target, &content);
        let local = remote.data.clone();
        let idle = plan(&local, Some(&remote), 0, &HashMap::new())
            .await
            .unwrap();
        assert!(idle.upload.is_none());

        let expansion = remote.upgrade(5).unwrap().clone();
        approval::approve_verified(&expansion, &expansion).unwrap();
        let planned = plan(&local, Some(&remote), 0, &HashMap::new())
            .await
            .unwrap();
        let prepared = planned.upload.unwrap();
        let content = prepared.content.clone();
        let remote = Snapshot::archived(load_prepared(prepared).await, "github", &target, &content);
        assert_eq!(remote.protocol, 5);

        // 远端已经是 V5，没有改动就不再上传
        let idle = plan(&local, Some(&remote), 0, &HashMap::new())
            .await
            .unwrap();
        assert!(idle.upload.is_none());
        approval::consume("github", &target).unwrap();
    }

    async fn snapshot_of(prepared: PreparedArchive) -> Snapshot {
        let content = prepared.content.clone();
        Snapshot::archived(load_prepared(prepared).await, "github", "target", &content)
    }

    /// 反复同步到不再需要上传；旧元数据的规整要占用头几轮
    async fn settle(mut local: SyncData, mut remote: Snapshot) -> (usize, SyncData, Snapshot) {
        for round in 0..5 {
            let planned = plan(&local, Some(&remote), 0, &HashMap::new())
                .await
                .unwrap();
            local = planned.merged;
            match planned.upload {
                Some(prepared) => remote = snapshot_of(prepared).await,
                None => return (round, local, remote),
            }
        }
        panic!("repeated syncs must stop uploading");
    }

    /// V5 的旧歌词来源不可变，本机独有的候选只留在本地，不能让每一轮都重新上传
    #[tokio::test]
    async fn local_only_candidates_stay_local_beside_a_v5_remote() {
        let files = android_v5_files();
        let android = load_files(&files).await;
        let same_data_in_v4 = archive::draft(&android.data, None, false)
            .unwrap()
            .prepare(None)
            .unwrap();
        let remote = Snapshot::archived(android, "github", "target", &[]);
        assert!(remote.upgrades.is_empty());
        let desktop = || SyncData {
            playlists: vec![named_playlist("桌面歌单", Vec::new())],
            ..Default::default()
        };
        let (v4_rounds, ..) = settle(desktop(), snapshot_of(same_data_in_v4).await).await;
        let (v5_rounds, mut local, remote) = settle(desktop(), remote).await;
        assert_eq!(v5_rounds, v4_rounds, "V5 must settle as soon as V4 does");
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
        let idle = plan(&local, Some(&remote), 0, &HashMap::new())
            .await
            .unwrap();
        assert!(idle.upload.is_none());
        assert_eq!(candidates(&idle.merged), 3);

        local.playlists[0].name = "改名后的歌单".into();
        local.playlists[0].modified_at += 1;
        let changed = plan(&local, Some(&remote), 0, &HashMap::new())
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

    #[tokio::test]
    async fn an_android_v5_backup_on_webdav_is_merged_and_then_left_alone() {
        let files = android_v5_files();
        let original = load_files(&files).await.data;
        let server = webdav_server(true, false, files).await;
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
        approval::approve_verified(&original, &original).unwrap();
        config.token = "fixture-replaced-credential".into();
        let changed =
            SyncProtocolUpgrade::new("github", github_target(&config, &head), b"backup", 0);
        assert!(approval::require(&changed).is_err());
        assert!(approval::approve_verified(&original, &changed).is_err());
        approval::consume("github", &original.target).unwrap();
    }
}
