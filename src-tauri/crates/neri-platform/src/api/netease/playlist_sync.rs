//! 把本地歌曲同步到网易云歌单（对齐 Android `NeteasePlaylistSync`、`NeteasePlaylistSyncRequests`、
//! `NeteasePlaylistBatchAdd`、`NeteasePlaylistSyncPolicy` 与 `NeteaseRemotePlaylist`）。
//!
//! 写入不可撤销，所以云端比对失败就整次放弃；被拒的批次二分拆开，只把真正被拒的歌隔离出来；
//! 限流或网络异常退避重试；遇到 524 先取易盾令牌走校验通道，目标是红心歌单时单曲再回退到红心接口。
//! 同步开始时记下账号，之后每次写请求前都核对，中途换号按 301 处理，不会写进另一个账号。

use std::collections::HashSet;
use std::future::Future;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::client::{json_i64, NeteaseClient};
use neri_common::error::{AppError, AppResult};

pub const ADD_BATCH_SIZE: usize = 50;
pub const SONG_DETAIL_BATCH_SIZE: usize = 300;
/// 前端据此提示登录，不当作普通失败
pub const SYNC_LOGIN_REQUIRED: &str = "NETEASE_SYNC_LOGIN_REQUIRED";

const USER_PLAYLIST_LIMIT: u32 = 1000;
const MAX_TRANSIENT_RETRIES: u32 = 3;
const BACKOFF_BASE: Duration = Duration::from_secs(1);
const CODE_OK: i64 = 200;
const CODE_SESSION_EXPIRED: i64 = 301;
const CODE_VERIFICATION_REQUIRED: i64 = 524;
const LIKED_SPECIAL_TYPE: i64 = 5;
/// 限流或服务暂不可用，退避后重试而不是拆分；-1 表示请求失败或响应无法解析
const TRANSIENT_CODES: [i64; 7] = [-1, -460, -462, 405, 406, 429, 503];
/// 登录失效拆开也救不回来；524 仍要拆开，把被拒的歌隔离出来
const WHOLE_BATCH_REJECTION_CODES: [i64; 2] = [301, 401];
const ARTIST_SEPARATORS: [&str; 7] = ["/", "&", " feat. ", " feat ", ",", "，", "、"];

/// 前端按曲目来源解析好的一首歌；解析不到网易云 id 的算作不支持
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NeteaseSyncSong {
    #[serde(default)]
    pub netease_id: Option<u64>,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub artist: String,
    #[serde(default)]
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum NeteaseSyncMessage {
    EmptySongs,
    NoSupportedSongs,
    LoginRequired,
    AllSynced,
    /// 云端比对失败，已停止同步以免误同步
    CompareFailed,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NeteaseSyncPlan {
    pub total_songs: usize,
    pub supported_songs: usize,
    pub skipped_unsupported: usize,
    pub skipped_existing: usize,
    /// 云端还没有的歌在输入里的下标，保持输入顺序
    pub pending: Vec<usize>,
    pub compare_succeeded: bool,
    pub message: Option<NeteaseSyncMessage>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NeteaseSyncResult {
    pub total_songs: usize,
    pub supported_songs: usize,
    pub skipped_unsupported: usize,
    pub skipped_existing: usize,
    pub added: usize,
    pub failed: usize,
    pub message: Option<NeteaseSyncMessage>,
    pub target_playlist_id: Option<u64>,
    /// 被网易云明确拒绝的歌，已计入 failed
    pub rejected_song_ids: Vec<u64>,
    pub rejection_message: Option<String>,
}

/// 当前账号自建、可以写入的歌单
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NeteaseRemotePlaylist {
    pub id: u64,
    pub name: String,
    pub track_count: i64,
}

/// 「我喜欢的音乐」查找结果；查不到和请求失败要分开，只有确认过的结果才能缓存
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LikedPlaylistLookup {
    Found(u64),
    Missing,
    SessionExpired,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Rejection {
    code: i64,
    message: Option<String>,
}

impl Rejection {
    fn reason(&self) -> String {
        self.message
            .clone()
            .unwrap_or_else(|| format!("code {}", self.code))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum AddOutcome {
    Ok,
    Rejected(Rejection),
    Transient { code: i64, message: Option<String> },
}

impl AddOutcome {
    fn rejected(code: i64, message: Option<String>) -> Self {
        Self::Rejected(Rejection { code, message })
    }

    fn account_switched() -> Self {
        Self::rejected(CODE_SESSION_EXPIRED, None)
    }

    fn failed_request(message: Option<String>) -> Self {
        Self::Transient { code: -1, message }
    }

    fn is_transient(&self) -> bool {
        matches!(self, Self::Transient { .. })
    }

    fn is_rejected_with(&self, code: i64) -> bool {
        matches!(self, Self::Rejected(rejection) if rejection.code == code)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct BatchAddResult {
    added: Vec<u64>,
    failed: Vec<u64>,
    /// failed 里被明确拒绝的歌，按被拒的先后
    rejections: Vec<(u64, Rejection)>,
}

#[derive(Debug, Clone)]
struct Candidate {
    index: usize,
    netease_id: u64,
    fingerprint: Option<String>,
}

#[derive(Debug, Clone, Default)]
struct CandidateSummary {
    supported: usize,
    skipped_unsupported: usize,
    skipped_existing: usize,
    candidates: Vec<Candidate>,
}

struct TrackSnapshot {
    track_ids: HashSet<u64>,
    fingerprints: HashSet<String>,
}

struct SongDetailSummary {
    ids: HashSet<u64>,
    fingerprints: HashSet<String>,
}

struct PreparedPlan {
    plan: NeteaseSyncPlan,
    candidates: Vec<Candidate>,
}

#[derive(Debug, Clone, Copy)]
enum SyncTarget {
    Liked,
    Playlist(u64),
}

impl From<Option<u64>> for SyncTarget {
    fn from(playlist_id: Option<u64>) -> Self {
        playlist_id.map_or(Self::Liked, Self::Playlist)
    }
}

/// 同步编排只依赖这些请求，测试可以按次序注入响应
trait SyncApi: Sync {
    fn has_login(&self) -> bool;
    /// 当前登录账号的摘要，写请求前与同步开始时的值核对
    fn account(&self) -> Option<String>;
    fn ensure_session(&self) -> impl Future<Output = ()> + Send;
    fn song_detail(&self, ids: &[u64]) -> impl Future<Output = AppResult<Value>> + Send;
    fn playlist_detail(&self, playlist_id: u64) -> impl Future<Output = AppResult<Value>> + Send;
    fn liked_playlist(&self) -> impl Future<Output = LikedPlaylistLookup> + Send;
    /// 写请求只以 `account` 的身份发出；发出前已经换号时实现方返回 301，不改用新账号的凭据
    fn add_tracks(
        &self,
        account: &str,
        playlist_id: u64,
        ids: &[u64],
        check_token: Option<&str>,
    ) -> impl Future<Output = AppResult<Value>> + Send;
    fn like_song(
        &self,
        account: &str,
        song_id: u64,
    ) -> impl Future<Output = AppResult<Value>> + Send;
    fn check_token(&self) -> impl Future<Output = AppResult<String>> + Send;
    fn pause(&self, delay: Duration) -> impl Future<Output = ()> + Send;
}

/// 批量提交只依赖这两个动作，拆分与退避规则可以脱离网络单独测试
trait BatchSink {
    fn add(&mut self, ids: &[u64]) -> impl Future<Output = AddOutcome> + Send;
    fn pause(&mut self, delay: Duration) -> impl Future<Output = ()> + Send;
}

struct ClientSyncApi<'a, M> {
    client: &'a NeteaseClient,
    uid: Option<u64>,
    mint_check_token: M,
}

impl<M, F> SyncApi for ClientSyncApi<'_, M>
where
    M: Fn() -> F + Sync,
    F: Future<Output = AppResult<String>> + Send,
{
    fn has_login(&self) -> bool {
        self.client.has_login()
    }

    fn account(&self) -> Option<String> {
        self.client.comment_account()
    }

    async fn ensure_session(&self) {
        self.client.ensure_weapi_session().await
    }

    async fn song_detail(&self, ids: &[u64]) -> AppResult<Value> {
        self.client.get_song_detail(ids).await
    }

    async fn playlist_detail(&self, playlist_id: u64) -> AppResult<Value> {
        self.client.get_playlist(playlist_id).await
    }

    async fn liked_playlist(&self) -> LikedPlaylistLookup {
        let Some(uid) = self.uid else {
            return LikedPlaylistLookup::Unknown;
        };
        match self
            .client
            .get_user_playlists(uid, USER_PLAYLIST_LIMIT, 0)
            .await
        {
            Ok(body) => parse_liked_lookup(&body, uid),
            Err(error) => {
                log::warn!(target: "netease", "liked playlist lookup failed: {error}");
                LikedPlaylistLookup::Unknown
            }
        }
    }

    async fn add_tracks(
        &self,
        account: &str,
        playlist_id: u64,
        ids: &[u64],
        check_token: Option<&str>,
    ) -> AppResult<Value> {
        self.client
            .add_playlist_tracks(account, playlist_id, ids, check_token)
            .await
    }

    async fn like_song(&self, account: &str, song_id: u64) -> AppResult<Value> {
        self.client.like_song_as(account, song_id).await
    }

    async fn check_token(&self) -> AppResult<String> {
        (self.mint_check_token)().await
    }

    async fn pause(&self, delay: Duration) {
        tokio::time::sleep(delay).await
    }
}

impl NeteaseClient {
    /// 当前账号自建、可以添加歌曲的歌单（对齐 Android fetchNeteaseRemotePlaylists）
    pub async fn sync_target_playlists(&self, uid: u64) -> AppResult<Vec<NeteaseRemotePlaylist>> {
        if !self.has_login() {
            return Err(AppError::Api(SYNC_LOGIN_REQUIRED.into()));
        }
        self.ensure_weapi_session().await;
        let body = self.get_user_playlists(uid, USER_PLAYLIST_LIMIT, 0).await?;
        parse_remote_playlists(&body, Some(uid))
    }

    /// 与云端比对，算出还需要同步的歌；`target_playlist_id` 为空表示「我喜欢的音乐」
    pub async fn prepare_playlist_sync(
        &self,
        uid: Option<u64>,
        target_playlist_id: Option<u64>,
        songs: &[NeteaseSyncSong],
    ) -> NeteaseSyncPlan {
        let api = ClientSyncApi {
            client: self,
            uid,
            mint_check_token: || {
                std::future::ready(Err(AppError::Api(
                    "planning never submits a verified write".into(),
                )))
            },
        };
        prepare_plan(&api, target_playlist_id.into(), songs)
            .await
            .plan
    }

    /// 比对后把云端还没有的歌写入目标歌单；`mint_check_token` 取评论同款的易盾令牌，只在遇到 524 时调用
    pub async fn sync_songs_to_playlist<M, F>(
        &self,
        uid: Option<u64>,
        target_playlist_id: Option<u64>,
        songs: &[NeteaseSyncSong],
        mint_check_token: M,
    ) -> NeteaseSyncResult
    where
        M: Fn() -> F + Sync,
        F: Future<Output = AppResult<String>> + Send,
    {
        let api = ClientSyncApi {
            client: self,
            uid,
            mint_check_token,
        };
        sync_songs(&api, target_playlist_id.into(), songs).await
    }
}

/// manipulate/tracks 的参数（对齐 Android buildNeteasePlaylistAddTracksParams）
pub(super) fn playlist_add_tracks_params(
    playlist_id: u64,
    song_ids: &[u64],
    check_token: Option<&str>,
) -> AppResult<Value> {
    if playlist_id == 0 {
        return Err(AppError::Api("playlistId must be positive".into()));
    }
    if song_ids.is_empty() {
        return Err(AppError::Api("songIds must not be empty".into()));
    }
    let ids = distinct_positive(song_ids);
    if ids.is_empty() {
        return Err(AppError::Api("songIds must contain a positive id".into()));
    }
    let csv = ids.iter().map(u64::to_string).collect::<Vec<_>>().join(",");
    let mut params = json!({
        "op": "add",
        "pid": playlist_id.to_string(),
        "id": playlist_id.to_string(),
        "tracks": csv,
        "trackIds": format!("[{csv}]"),
        "imme": "true",
    });
    if let Some(token) = check_token.filter(|token| !token.trim().is_empty()) {
        params["checkToken"] = json!(token);
    }
    Ok(params)
}

async fn prepare_plan<A: SyncApi>(
    api: &A,
    target: SyncTarget,
    songs: &[NeteaseSyncSong],
) -> PreparedPlan {
    let total = songs.len();
    if matches!(target, SyncTarget::Playlist(0)) {
        return unresolved_plan(
            total,
            &CandidateSummary::default(),
            NeteaseSyncMessage::CompareFailed,
        );
    }
    if songs.is_empty() {
        return unresolved_plan(
            0,
            &CandidateSummary::default(),
            NeteaseSyncMessage::EmptySongs,
        );
    }
    let local = local_candidates(songs);
    if local.candidates.is_empty() {
        return unresolved_plan(total, &local, NeteaseSyncMessage::NoSupportedSongs);
    }
    if !api.has_login() {
        return unresolved_plan(total, &local, NeteaseSyncMessage::LoginRequired);
    }
    api.ensure_session().await;
    let validated = validate_candidates(api, local).await;
    if validated.candidates.is_empty() {
        return unresolved_plan(total, &validated, NeteaseSyncMessage::NoSupportedSongs);
    }
    let target_id = match target {
        SyncTarget::Playlist(id) => id,
        SyncTarget::Liked => match resolve_liked_playlist(api).await {
            Some(Some(id)) => id,
            _ => return unresolved_plan(total, &validated, NeteaseSyncMessage::CompareFailed),
        },
    };
    compare_with_playlist(api, target_id, total, validated).await
}

fn unresolved_plan(
    total: usize,
    summary: &CandidateSummary,
    message: NeteaseSyncMessage,
) -> PreparedPlan {
    PreparedPlan {
        plan: NeteaseSyncPlan {
            total_songs: total,
            supported_songs: summary.supported,
            skipped_unsupported: summary.skipped_unsupported,
            skipped_existing: summary.skipped_existing,
            pending: Vec::new(),
            compare_succeeded: false,
            message: Some(message),
        },
        candidates: Vec::new(),
    }
}

async fn compare_with_playlist<A: SyncApi>(
    api: &A,
    playlist_id: u64,
    total: usize,
    validated: CandidateSummary,
) -> PreparedPlan {
    let Some(snapshot) = playlist_snapshot(api, playlist_id).await else {
        return unresolved_plan(total, &validated, NeteaseSyncMessage::CompareFailed);
    };
    let mut skipped_existing = validated.skipped_existing;
    let mut pending = Vec::with_capacity(validated.candidates.len());
    for candidate in validated.candidates {
        let exists = snapshot.track_ids.contains(&candidate.netease_id)
            || candidate
                .fingerprint
                .as_ref()
                .is_some_and(|fingerprint| snapshot.fingerprints.contains(fingerprint));
        if exists {
            skipped_existing += 1;
        } else {
            pending.push(candidate);
        }
    }
    PreparedPlan {
        plan: NeteaseSyncPlan {
            total_songs: total,
            supported_songs: validated.supported,
            skipped_unsupported: validated.skipped_unsupported,
            skipped_existing,
            pending: pending.iter().map(|candidate| candidate.index).collect(),
            compare_succeeded: true,
            message: pending.is_empty().then_some(NeteaseSyncMessage::AllSynced),
        },
        candidates: pending,
    }
}

async fn sync_songs<A: SyncApi>(
    api: &A,
    target: SyncTarget,
    songs: &[NeteaseSyncSong],
) -> NeteaseSyncResult {
    // 账号在比对开始前就锁定：比对途中换号，后面的写请求一律按 301 拒绝
    let account = api.account();
    let target_id = match target {
        SyncTarget::Playlist(id) => id,
        // 未登录时红心歌单必然查不到，按比对阶段同样的本地检查给出结论，不发请求
        SyncTarget::Liked if songs.is_empty() || !api.has_login() => {
            return plan_result(&prepare_plan(api, target, songs).await.plan, 0);
        }
        SyncTarget::Liked => match resolve_liked_playlist(api).await {
            Some(Some(id)) => id,
            _ => return empty_result(songs.len(), NeteaseSyncMessage::CompareFailed),
        },
    };
    let PreparedPlan { plan, candidates } =
        prepare_plan(api, SyncTarget::Playlist(target_id), songs).await;
    if !plan.compare_succeeded || candidates.is_empty() {
        return plan_result(&plan, target_id);
    }
    let ids: Vec<u64> = candidates
        .iter()
        .map(|candidate| candidate.netease_id)
        .collect();
    let mut session = AddSession::new(api, target_id, account);
    let added = add_in_batches(&mut session, &ids, ADD_BATCH_SIZE).await;
    let reconciled = reconcile(api, target_id, added).await;
    let (unresolved, unsupported) = classify_failures(
        &reconciled.failed,
        SONG_DETAIL_BATCH_SIZE,
        |ids| async move { resolvable_song_ids(api, &ids).await },
    )
    .await;
    let rejections: Vec<&(u64, Rejection)> = reconciled
        .rejections
        .iter()
        .filter(|(id, _)| unresolved.contains(id))
        .collect();
    NeteaseSyncResult {
        added: reconciled.added.len(),
        failed: unresolved.len(),
        skipped_unsupported: plan.skipped_unsupported + unsupported,
        rejected_song_ids: rejections.iter().map(|(id, _)| *id).collect(),
        rejection_message: rejections.first().map(|(_, rejection)| rejection.reason()),
        ..plan_result(&plan, target_id)
    }
}

fn empty_result(total: usize, message: NeteaseSyncMessage) -> NeteaseSyncResult {
    NeteaseSyncResult {
        total_songs: total,
        supported_songs: 0,
        skipped_unsupported: 0,
        skipped_existing: 0,
        added: 0,
        failed: 0,
        message: Some(message),
        target_playlist_id: None,
        rejected_song_ids: Vec::new(),
        rejection_message: None,
    }
}

fn plan_result(plan: &NeteaseSyncPlan, target_id: u64) -> NeteaseSyncResult {
    NeteaseSyncResult {
        total_songs: plan.total_songs,
        supported_songs: plan.supported_songs,
        skipped_unsupported: plan.skipped_unsupported,
        skipped_existing: plan.skipped_existing,
        message: plan.message,
        target_playlist_id: (target_id > 0).then_some(target_id),
        ..empty_result(0, NeteaseSyncMessage::EmptySongs)
    }
}

/// 同一首网易云歌曲只保留最先出现的一条，重复的计入已存在
fn local_candidates(songs: &[NeteaseSyncSong]) -> CandidateSummary {
    let mut seen = HashSet::new();
    let mut summary = CandidateSummary::default();
    for (index, song) in songs.iter().enumerate() {
        let Some(netease_id) = song.netease_id.filter(|id| *id > 0) else {
            continue;
        };
        if !seen.insert(netease_id) {
            summary.skipped_existing += 1;
            continue;
        }
        summary.candidates.push(Candidate {
            index,
            netease_id,
            fingerprint: fingerprint(&song.name, &song.artist, song.duration_ms as i64),
        });
    }
    summary.supported = summary.candidates.len();
    summary.skipped_unsupported = songs.len() - summary.supported - summary.skipped_existing;
    summary
}

/// 详情接口确认不存在的 id 才剔除；查询失败时保留整页，交给写入阶段判断
async fn validate_candidates<A: SyncApi>(api: &A, summary: CandidateSummary) -> CandidateSummary {
    let mut skipped_unsupported = summary.skipped_unsupported;
    let mut validated = Vec::with_capacity(summary.candidates.len());
    for chunk in summary.candidates.chunks(SONG_DETAIL_BATCH_SIZE) {
        let ids: Vec<u64> = chunk.iter().map(|candidate| candidate.netease_id).collect();
        let Some(resolved) = resolvable_song_ids(api, &ids).await else {
            validated.extend_from_slice(chunk);
            continue;
        };
        for candidate in chunk {
            if resolved.contains(&candidate.netease_id) {
                validated.push(candidate.clone());
            } else {
                skipped_unsupported += 1;
                log::warn!(target: "netease", "sync skipped unknown song id {}", candidate.netease_id);
            }
        }
    }
    CandidateSummary {
        supported: validated.len(),
        skipped_unsupported,
        skipped_existing: summary.skipped_existing,
        candidates: validated,
    }
}

/// 已登录却回 301 时预热一次会话再重试一次（对齐 Android retryNeteaseSessionRequest）
async fn retry_expired_session<A, F, Fut>(api: &A, first: Value, request: F) -> AppResult<Value>
where
    A: SyncApi,
    F: FnOnce() -> Fut,
    Fut: Future<Output = AppResult<Value>>,
{
    if response_code(&first) != CODE_SESSION_EXPIRED || !api.has_login() {
        return Ok(first);
    }
    api.ensure_session().await;
    request().await
}

/// 返回 None 表示没查到（请求失败或响应不完整），和「确认这些 id 都不存在」分开
async fn song_detail_summary<A: SyncApi>(api: &A, ids: &[u64]) -> Option<SongDetailSummary> {
    let first = api.song_detail(ids).await.ok()?;
    let body = retry_expired_session(api, first, || api.song_detail(ids))
        .await
        .ok()?;
    parse_song_detail_summary(&body)
}

async fn resolvable_song_ids<A: SyncApi>(api: &A, ids: &[u64]) -> Option<HashSet<u64>> {
    if ids.is_empty() {
        return Some(HashSet::new());
    }
    song_detail_summary(api, ids)
        .await
        .map(|summary| summary.ids)
}

/// 歌单里的曲目 id（已去重）与声明的曲目数；查询失败时返回 None
async fn playlist_track_ids<A: SyncApi>(api: &A, playlist_id: u64) -> Option<(Vec<u64>, i64)> {
    let first = match api.playlist_detail(playlist_id).await {
        Ok(body) => body,
        Err(error) => {
            log::warn!(target: "netease", "sync playlist detail failed: {error}");
            return None;
        }
    };
    let body = retry_expired_session(api, first, || api.playlist_detail(playlist_id))
        .await
        .ok()?;
    parse_playlist_track_ids(&body)
}

/// 本批详情没覆盖到全部请求的 id 时返回 None：漏掉的那首可能正是换了 id 的同一首歌
async fn complete_song_details<A: SyncApi>(api: &A, ids: &[u64]) -> Option<SongDetailSummary> {
    let summary = song_detail_summary(api, ids).await?;
    ids.iter()
        .all(|id| summary.ids.contains(id))
        .then_some(summary)
}

async fn playlist_snapshot<A: SyncApi>(api: &A, playlist_id: u64) -> Option<TrackSnapshot> {
    let (track_ids, track_count) = playlist_track_ids(api, playlist_id).await?;
    if (track_ids.len() as i64) < track_count {
        // 少给的 id 可能正是换了 id 的同一首歌，只比对一部分会把它当新歌写进去
        log::warn!(
            target: "netease",
            "sync playlist detail listed {} of {track_count} track ids",
            track_ids.len()
        );
        return None;
    }
    let mut fingerprints = HashSet::new();
    for chunk in track_ids.chunks(SONG_DETAIL_BATCH_SIZE) {
        // 缺一页（或页里缺歌）的指纹就认不出换了 id 的同一首歌，所以整次比对作废
        let Some(summary) = complete_song_details(api, chunk).await else {
            log::warn!(target: "netease", "sync song detail page incomplete, comparison abandoned");
            return None;
        };
        fingerprints.extend(summary.fingerprints);
    }
    Some(TrackSnapshot {
        track_ids: track_ids.into_iter().collect(),
        fingerprints,
    })
}

/// Some(None) 表示确认没有红心歌单；None 表示没查清
async fn resolve_liked_playlist<A: SyncApi>(api: &A) -> Option<Option<u64>> {
    let mut lookup = api.liked_playlist().await;
    if lookup == LikedPlaylistLookup::SessionExpired && api.has_login() {
        api.ensure_session().await;
        lookup = api.liked_playlist().await;
    }
    match lookup {
        LikedPlaylistLookup::Found(id) => Some(Some(id)),
        LikedPlaylistLookup::Missing => Some(None),
        LikedPlaylistLookup::SessionExpired | LikedPlaylistLookup::Unknown => None,
    }
}

/// 失败的歌如果其实已经在云端（例如超时后服务端已写入），改记为成功
async fn reconcile<A: SyncApi>(
    api: &A,
    playlist_id: u64,
    mut result: BatchAddResult,
) -> BatchAddResult {
    if result.failed.is_empty() {
        return result;
    }
    // 只需确认失败的 id 是否已在歌单里，不必拉指纹；列表不全也不妨碍，列出来的都确实在歌单里
    if let Some((track_ids, _)) = playlist_track_ids(api, playlist_id).await {
        let track_ids: HashSet<u64> = track_ids.into_iter().collect();
        let (recovered, failed): (Vec<u64>, Vec<u64>) =
            result.failed.iter().partition(|id| track_ids.contains(id));
        result.added.extend(recovered);
        result.failed = failed;
    }
    let failed = &result.failed;
    result.rejections.retain(|(id, _)| failed.contains(id));
    result
}

/// 失败的歌再查一次详情：确认不存在的计为不支持，其余（包括查不到的）仍算失败
async fn classify_failures<F, Fut>(
    failed: &[u64],
    batch_size: usize,
    mut resolve: F,
) -> (Vec<u64>, usize)
where
    F: FnMut(Vec<u64>) -> Fut,
    Fut: Future<Output = Option<HashSet<u64>>>,
{
    assert!(batch_size > 0, "batch size must be positive");
    let mut unresolved = Vec::new();
    let mut unsupported = 0;
    for chunk in distinct_positive(failed).chunks(batch_size) {
        match resolve(chunk.to_vec()).await {
            None => unresolved.extend_from_slice(chunk),
            Some(resolved) => {
                for id in chunk {
                    if resolved.contains(id) {
                        unresolved.push(*id);
                    } else {
                        unsupported += 1;
                    }
                }
            }
        }
    }
    (unresolved, unsupported)
}

async fn add_in_batches<S: BatchSink>(
    sink: &mut S,
    song_ids: &[u64],
    batch_size: usize,
) -> BatchAddResult {
    assert!(batch_size > 0, "batch size must be positive");
    let mut adder = BatchAdder::default();
    for batch in distinct_positive(song_ids).chunks(batch_size) {
        adder.submit(sink, batch).await;
    }
    adder.result
}

#[derive(Default)]
struct BatchAdder {
    result: BatchAddResult,
    transient_retries: u32,
    stopped: bool,
}

impl BatchAdder {
    async fn submit<S: BatchSink>(&mut self, sink: &mut S, batch: &[u64]) {
        // 深度优先处理拆开的两半，顺序与 Android 递归提交一致
        let mut stack = vec![batch.to_vec()];
        while let Some(ids) = stack.pop() {
            if self.stopped {
                self.result.failed.extend(ids);
                continue;
            }
            match sink.add(&ids).await {
                AddOutcome::Ok => self.result.added.extend(ids),
                AddOutcome::Rejected(rejection)
                    if ids.len() > 1 && !WHOLE_BATCH_REJECTION_CODES.contains(&rejection.code) =>
                {
                    // 二分拆分的请求数有上限，不会跳过还没试过的歌
                    let (left, right) = ids.split_at(ids.len() / 2);
                    stack.push(right.to_vec());
                    stack.push(left.to_vec());
                }
                AddOutcome::Rejected(rejection) => {
                    log::warn!(
                        target: "netease",
                        "sync rejected {} songs: code={}",
                        ids.len(),
                        rejection.code
                    );
                    self.result
                        .rejections
                        .extend(ids.iter().map(|id| (*id, rejection.clone())));
                    self.result.failed.extend(ids);
                }
                AddOutcome::Transient { code, .. } => {
                    if self.transient_retries >= MAX_TRANSIENT_RETRIES {
                        log::warn!(target: "netease", "sync stopped after repeated failures: code={code}");
                        self.stopped = true;
                        self.result.failed.extend(ids);
                        continue;
                    }
                    sink.pause(backoff(self.transient_retries)).await;
                    self.transient_retries += 1;
                    stack.push(ids);
                }
            }
        }
    }
}

/// 一次同步的写入会话（对齐 Android NeteasePlaylistAddSession）
struct AddSession<'a, A> {
    api: &'a A,
    playlist_id: u64,
    account: Option<String>,
    /// 只缓存确认过的结果，查询失败下一首再查
    liked_playlist: Option<Option<u64>>,
    /// 令牌整次同步只取一次；取不到记为空串，之后不再取
    check_token: Option<String>,
    use_verified: bool,
    /// 红心回退的退避次数由所有歌共享
    like_retries: u32,
}

impl<'a, A: SyncApi> AddSession<'a, A> {
    fn new(api: &'a A, playlist_id: u64, account: Option<String>) -> Self {
        Self {
            api,
            playlist_id,
            account,
            liked_playlist: None,
            check_token: None,
            use_verified: false,
            like_retries: 0,
        }
    }

    fn same_account(&self) -> bool {
        self.account.is_some() && self.api.account() == self.account
    }

    /// 写请求带上的账号；same_account() 为 false 时不会发出，所以空串不会真的用上
    fn bound_account(&self) -> String {
        self.account.clone().unwrap_or_default()
    }

    /// 写请求：发出前核对账号；已登录却回 301 时预热会话，账号没变才重试一次
    async fn bound_write<F, Fut>(&self, request: F) -> AddOutcome
    where
        F: Fn() -> Fut,
        Fut: Future<Output = AppResult<Value>>,
    {
        if !self.same_account() {
            return AddOutcome::account_switched();
        }
        let first = match request().await {
            Ok(body) => body,
            Err(error) => return AddOutcome::failed_request(Some(error.to_string())),
        };
        if response_code(&first) != CODE_SESSION_EXPIRED || !self.api.has_login() {
            return parse_add_outcome(&first);
        }
        if !self.same_account() {
            return AddOutcome::account_switched();
        }
        self.api.ensure_session().await;
        if !self.same_account() {
            return AddOutcome::account_switched();
        }
        match request().await {
            Ok(body) => parse_add_outcome(&body),
            Err(_) => AddOutcome::failed_request(None),
        }
    }

    async fn add_batch(&mut self, ids: &[u64]) -> AddOutcome {
        if self.use_verified {
            match self.add_verified(ids).await {
                // 校验通道明确拒绝了这批（令牌可能已失效），服务端没有写入：退出校验模式，让普通通道试一次；
                // 结果未知或账号失效时照原样返回，不换通道重发
                Some(AddOutcome::Rejected(rejection))
                    if !WHOLE_BATCH_REJECTION_CODES.contains(&rejection.code) =>
                {
                    self.use_verified = false;
                }
                Some(outcome) => return outcome,
                None => {}
            }
        }
        let (api, playlist_id, account) = (self.api, self.playlist_id, self.bound_account());
        let outcome = self
            .bound_write(|| api.add_tracks(&account, playlist_id, ids, None))
            .await;
        if !outcome.is_rejected_with(CODE_VERIFICATION_REQUIRED) {
            return outcome;
        }
        // 先过云端校验，避免把需要令牌的整批歌反复拆开提交
        let Some(verified) = self.add_verified(ids).await else {
            return outcome;
        };
        // 校验写成功或结果未知（如读响应超时）都留在校验通道，退避重发这批时不换回普通通道
        if !matches!(verified, AddOutcome::Rejected(_)) {
            self.use_verified = true;
        }
        verified
    }

    /// None 表示没有可用的令牌，调用方保留原来的结果
    async fn add_verified(&mut self, ids: &[u64]) -> Option<AddOutcome> {
        self.account.as_ref()?;
        if !self.same_account() {
            return Some(AddOutcome::account_switched());
        }
        if self.check_token.is_none() {
            // 歌单写入与评论用同一个网页业务的易盾令牌
            let token = self.api.check_token().await.unwrap_or_else(|error| {
                log::warn!(target: "netease", "playlist verification unavailable: {error}");
                String::new()
            });
            self.check_token = Some(token);
        }
        if !self.same_account() {
            return Some(AddOutcome::account_switched());
        }
        let token = self
            .check_token
            .clone()
            .filter(|token| !token.trim().is_empty())?;
        let (api, playlist_id, account) = (self.api, self.playlist_id, self.bound_account());
        Some(
            self.bound_write(|| api.add_tracks(&account, playlist_id, ids, Some(&token)))
                .await,
        )
    }

    async fn add_liked_song(&mut self, song_id: u64, rejected: AddOutcome) -> AddOutcome {
        let (api, account) = (self.api, self.bound_account());
        let mut outcome = self.bound_write(|| api.like_song(&account, song_id)).await;
        while outcome.is_transient() && self.like_retries < MAX_TRANSIENT_RETRIES {
            api.pause(backoff(self.like_retries)).await;
            self.like_retries += 1;
            outcome = self.bound_write(|| api.like_song(&account, song_id)).await;
        }
        // 红心接口暂时不可用时保留原来的拒绝，不中断其它还能正常添加的歌
        if outcome.is_transient() {
            rejected
        } else {
            outcome
        }
    }
}

impl<A: SyncApi> BatchSink for AddSession<'_, A> {
    async fn add(&mut self, ids: &[u64]) -> AddOutcome {
        let outcome = self.add_batch(ids).await;
        let [song_id] = ids else {
            return outcome;
        };
        if !outcome.is_rejected_with(CODE_VERIFICATION_REQUIRED) {
            return outcome;
        }
        let liked = match self.liked_playlist {
            Some(cached) => cached,
            None => {
                let resolved = resolve_liked_playlist(self.api).await;
                if resolved.is_some() {
                    self.liked_playlist = resolved;
                }
                resolved.flatten()
            }
        };
        if liked == Some(self.playlist_id) {
            self.add_liked_song(*song_id, outcome).await
        } else {
            outcome
        }
    }

    async fn pause(&mut self, delay: Duration) {
        self.api.pause(delay).await
    }
}

fn backoff(retries: u32) -> Duration {
    BACKOFF_BASE * (1 << retries)
}

fn distinct_positive(ids: &[u64]) -> Vec<u64> {
    let mut seen = HashSet::new();
    ids.iter()
        .copied()
        .filter(|id| *id > 0 && seen.insert(*id))
        .collect()
}

fn response_code(body: &Value) -> i64 {
    json_i64(&body["code"]).unwrap_or(-1)
}

/// 网易云的错误原因可能放在 message 或 msg
fn response_message(body: &Value) -> Option<String> {
    ["message", "msg"]
        .iter()
        .filter_map(|key| body[*key].as_str())
        .find(|text| !text.trim().is_empty())
        .map(str::to_owned)
}

fn parse_add_outcome(body: &Value) -> AddOutcome {
    let code = response_code(body);
    if code == CODE_OK {
        return AddOutcome::Ok;
    }
    let message = response_message(body);
    if TRANSIENT_CODES.contains(&code) {
        AddOutcome::Transient { code, message }
    } else {
        AddOutcome::rejected(code, message)
    }
}

/// 创建者是本人且 specialType == 5 的歌单；歌单列表缺失按没查清处理
fn parse_liked_lookup(body: &Value, uid: u64) -> LikedPlaylistLookup {
    match json_i64(&body["code"]) {
        Some(CODE_OK) => {}
        Some(CODE_SESSION_EXPIRED) => return LikedPlaylistLookup::SessionExpired,
        _ => return LikedPlaylistLookup::Unknown,
    }
    let Some(playlists) = body["playlist"].as_array() else {
        return LikedPlaylistLookup::Unknown;
    };
    playlists
        .iter()
        .find_map(|playlist| {
            let creator = json_i64(&playlist["creator"]["userId"]).unwrap_or(-1);
            let special = json_i64(&playlist["specialType"]).unwrap_or(0);
            let id = positive_id(&playlist["id"])?;
            (creator == uid as i64 && special == LIKED_SPECIAL_TYPE).then_some(id)
        })
        .map_or(LikedPlaylistLookup::Missing, LikedPlaylistLookup::Found)
}

/// 用户歌单列表里本人创建的歌单（对齐 Android parseNeteaseRemotePlaylists）
pub fn parse_remote_playlists(
    body: &Value,
    owner_user_id: Option<u64>,
) -> AppResult<Vec<NeteaseRemotePlaylist>> {
    let code = response_code(body);
    if code != CODE_OK {
        let message = body["msg"].as_str().map(str::trim).unwrap_or_default();
        return Err(AppError::Api(if message.is_empty() {
            format!("NetEase playlist request failed with code {code}")
        } else {
            message.to_owned()
        }));
    }
    let Some(items) = body["playlist"]
        .as_array()
        .or_else(|| body["playlists"].as_array())
    else {
        return Err(AppError::Api(
            "NetEase playlist response is missing the playlist list".into(),
        ));
    };
    let mut seen = HashSet::new();
    Ok(items
        .iter()
        .filter(|item| item.is_object())
        .filter(|item| {
            let creator = json_i64(&item["creator"]["userId"]).unwrap_or(0);
            owner_user_id.is_none_or(|owner| creator == owner as i64)
        })
        .filter_map(|item| {
            let id = positive_id(&item["id"])?;
            let name = item["name"].as_str().unwrap_or_default().trim();
            (!name.is_empty() && seen.insert(id)).then(|| NeteaseRemotePlaylist {
                id,
                name: name.to_owned(),
                track_count: json_i64(&item["trackCount"]).unwrap_or(0),
            })
        })
        .collect())
}

/// 歌单详情里的曲目 id（保持云端顺序、去重）与声明的曲目数
fn parse_playlist_track_ids(body: &Value) -> Option<(Vec<u64>, i64)> {
    if response_code(body) != CODE_OK {
        return None;
    }
    // 没有 playlist 对象说明响应不完整，不能当成空歌单放行写入
    let playlist = body
        .get("playlist")
        .filter(|playlist| playlist.is_object())?;
    let ids = playlist["trackIds"]
        .as_array()
        .map(|items| {
            let ids: Vec<u64> = items
                .iter()
                .filter_map(|item| positive_id(&item["id"]))
                .collect();
            distinct_positive(&ids)
        })
        .unwrap_or_default();
    let count = json_i64(&playlist["trackCount"]).unwrap_or(ids.len() as i64);
    Some((ids, count))
}

fn parse_song_detail_summary(body: &Value) -> Option<SongDetailSummary> {
    if response_code(body) != CODE_OK {
        return None;
    }
    // 缺 songs 是响应不完整，只有明确返回的空数组才表示这些 id 都查无此歌
    let songs = body["songs"].as_array()?;
    let mut summary = SongDetailSummary {
        ids: HashSet::new(),
        fingerprints: HashSet::new(),
    };
    for song in songs {
        if let Some(id) = positive_id(&song["id"]) {
            summary.ids.insert(id);
        }
        let name = song["name"].as_str().unwrap_or_default();
        let duration = json_i64(&song["dt"]).unwrap_or(0);
        if let Some(fingerprint) = fingerprint(name, &song_artist(song), duration) {
            summary.fingerprints.insert(fingerprint);
        }
    }
    Some(summary)
}

fn song_artist(song: &Value) -> String {
    song["ar"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|artist| artist["name"].as_str().map(str::trim))
        .filter(|name| !name.is_empty())
        .collect::<Vec<_>>()
        .join(" / ")
}

/// 歌名、歌手和 5 秒档的时长；本地改过名的歌由调用方传原始名字
fn fingerprint(name: &str, artist: &str, duration_ms: i64) -> Option<String> {
    let name = normalize_token(name);
    let artist = normalize_artist(artist);
    if name.is_empty() || artist.is_empty() {
        return None;
    }
    let bucket = if duration_ms > 0 {
        (duration_ms + 2_500) / 5_000
    } else {
        0
    };
    Some(format!("{name}|{artist}|{bucket}"))
}

fn normalize_token(raw: &str) -> String {
    raw.to_lowercase()
        .chars()
        .filter(|ch| ch.is_alphanumeric())
        .collect()
}

fn normalize_artist(raw: &str) -> String {
    let mut names: Vec<String> = split_artists(raw)
        .into_iter()
        .map(normalize_token)
        .filter(|name| !name.is_empty())
        .collect();
    names.sort();
    names.dedup();
    names.join("|")
}

/// 每个位置按顺序尝试分隔符，与 Kotlin splitToSequence(vararg) 的匹配规则一致
fn split_artists(raw: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut position = 0;
    while position < raw.len() {
        let rest = &raw[position..];
        if let Some(separator) = ARTIST_SEPARATORS
            .iter()
            .find(|separator| rest.starts_with(**separator))
        {
            parts.push(&raw[start..position]);
            position += separator.len();
            start = position;
        } else {
            position += rest.chars().next().map_or(1, char::len_utf8);
        }
    }
    parts.push(&raw[start..]);
    parts
}

fn positive_id(value: &Value) -> Option<u64> {
    json_i64(value).filter(|id| *id > 0).map(|id| id as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use parking_lot::Mutex;
    use std::collections::VecDeque;
    use std::sync::Arc;

    const UID: u64 = 7;
    const REJECTED_MESSAGE: &str = "当前环境异常，已取消喜欢";

    #[derive(Debug, Clone, PartialEq, Eq)]
    enum Call {
        Ensure,
        SongDetail(Vec<u64>),
        PlaylistDetail(u64),
        Liked,
        Add {
            playlist: u64,
            ids: Vec<u64>,
            token: Option<String>,
        },
        Like(u64),
        Token,
        Pause(u128),
    }

    type Handler = Box<dyn Fn(&Call) -> Option<Value> + Send + Sync>;

    /// 按调用注入响应；`fail(..)` 模拟请求失败，返回 None 时走默认响应
    struct MockApi {
        login: bool,
        account: Arc<Mutex<Option<String>>>,
        calls: Mutex<Vec<Call>>,
        /// 每个写请求声明的账号，按发出顺序
        write_accounts: Mutex<Vec<String>>,
        handler: Handler,
    }

    impl MockApi {
        fn new(
            login: bool,
            handler: impl Fn(&Call) -> Option<Value> + Send + Sync + 'static,
        ) -> Self {
            let account = login.then(|| "account-a".to_string());
            Self::with_account(login, Arc::new(Mutex::new(account)), handler)
        }

        fn with_account(
            login: bool,
            account: Arc<Mutex<Option<String>>>,
            handler: impl Fn(&Call) -> Option<Value> + Send + Sync + 'static,
        ) -> Self {
            Self {
                login,
                account,
                calls: Mutex::new(Vec::new()),
                write_accounts: Mutex::new(Vec::new()),
                handler: Box::new(handler),
            }
        }

        fn call(&self, call: Call) -> AppResult<Value> {
            self.calls.lock().push(call.clone());
            let value = (self.handler)(&call).unwrap_or_else(|| default_reply(&call));
            match value.get("__error").and_then(Value::as_str) {
                Some(message) => Err(AppError::Api(message.into())),
                None => Ok(value),
            }
        }

        fn calls(&self) -> Vec<Call> {
            self.calls.lock().clone()
        }

        fn count(&self, matches: impl Fn(&Call) -> bool) -> usize {
            self.calls
                .lock()
                .iter()
                .filter(|call| matches(call))
                .count()
        }

        fn adds(&self) -> Vec<(Vec<u64>, Option<String>)> {
            self.calls
                .lock()
                .iter()
                .filter_map(|call| match call {
                    Call::Add { ids, token, .. } => Some((ids.clone(), token.clone())),
                    _ => None,
                })
                .collect()
        }

        fn pauses(&self) -> Vec<u128> {
            self.calls
                .lock()
                .iter()
                .filter_map(|call| match call {
                    Call::Pause(ms) => Some(*ms),
                    _ => None,
                })
                .collect()
        }
    }

    impl SyncApi for MockApi {
        fn has_login(&self) -> bool {
            self.login
        }

        fn account(&self) -> Option<String> {
            self.account.lock().clone()
        }

        async fn ensure_session(&self) {
            let _ = self.call(Call::Ensure);
        }

        async fn song_detail(&self, ids: &[u64]) -> AppResult<Value> {
            self.call(Call::SongDetail(ids.to_vec()))
        }

        async fn playlist_detail(&self, playlist_id: u64) -> AppResult<Value> {
            self.call(Call::PlaylistDetail(playlist_id))
        }

        async fn liked_playlist(&self) -> LikedPlaylistLookup {
            match self.call(Call::Liked) {
                Ok(body) => parse_liked_lookup(&body, UID),
                Err(_) => LikedPlaylistLookup::Unknown,
            }
        }

        async fn add_tracks(
            &self,
            account: &str,
            playlist_id: u64,
            ids: &[u64],
            check_token: Option<&str>,
        ) -> AppResult<Value> {
            self.write_accounts.lock().push(account.to_owned());
            self.call(Call::Add {
                playlist: playlist_id,
                ids: ids.to_vec(),
                token: check_token.map(str::to_owned),
            })
        }

        async fn like_song(&self, account: &str, song_id: u64) -> AppResult<Value> {
            self.write_accounts.lock().push(account.to_owned());
            self.call(Call::Like(song_id))
        }

        async fn check_token(&self) -> AppResult<String> {
            self.call(Call::Token)
                .map(|value| value.as_str().unwrap_or_default().to_owned())
        }

        async fn pause(&self, delay: Duration) {
            let _ = self.call(Call::Pause(delay.as_millis()));
        }
    }

    fn default_reply(call: &Call) -> Value {
        match call {
            Call::SongDetail(ids) => details(ids),
            Call::PlaylistDetail(_) => playlist(&[]),
            Call::Liked => liked(91),
            Call::Token => fail("verification unavailable"),
            _ => ok(),
        }
    }

    /// 依次给出响应，最后一个重复使用
    struct Seq(Mutex<VecDeque<Value>>);

    impl Seq {
        fn next(&self) -> Value {
            let mut queue = self.0.lock();
            if queue.len() > 1 {
                queue.pop_front().unwrap()
            } else {
                queue.front().cloned().unwrap()
            }
        }
    }

    fn seq(values: impl IntoIterator<Item = Value>) -> Seq {
        Seq(Mutex::new(values.into_iter().collect()))
    }

    fn ok() -> Value {
        json!({"code": 200})
    }

    fn code(code: i64) -> Value {
        json!({"code": code})
    }

    fn fail(message: &str) -> Value {
        json!({"__error": message})
    }

    fn rejected_524() -> Value {
        json!({"code": 524, "message": REJECTED_MESSAGE})
    }

    fn details(ids: &[u64]) -> Value {
        let songs: Vec<Value> = ids
            .iter()
            .map(|id| json!({"id": id, "name": format!("song-{id}"), "ar": [{"name": "artist"}], "dt": 1000}))
            .collect();
        json!({"code": 200, "songs": songs})
    }

    fn playlist(ids: &[u64]) -> Value {
        let track_ids: Vec<Value> = ids.iter().map(|id| json!({"id": id})).collect();
        json!({"code": 200, "playlist": {"trackIds": track_ids, "trackCount": ids.len()}})
    }

    fn liked(id: u64) -> Value {
        json!({"code": 200, "playlist": [{"id": id, "specialType": 5, "creator": {"userId": UID}}]})
    }

    fn no_liked() -> Value {
        json!({"code": 200, "playlist": []})
    }

    fn song(id: u64) -> NeteaseSyncSong {
        named(id, &format!("song-{id}"))
    }

    fn named(id: u64, name: &str) -> NeteaseSyncSong {
        NeteaseSyncSong {
            netease_id: Some(id),
            name: name.into(),
            artist: "artist".into(),
            duration_ms: 1000,
        }
    }

    fn unsupported() -> NeteaseSyncSong {
        NeteaseSyncSong {
            netease_id: None,
            ..song(2)
        }
    }

    fn songs(ids: impl IntoIterator<Item = u64>) -> Vec<NeteaseSyncSong> {
        ids.into_iter().map(song).collect()
    }

    fn rejection(code: i64, message: Option<&str>) -> AddOutcome {
        AddOutcome::rejected(code, message.map(str::to_owned))
    }

    /// 与 Android mixedBatchClient 一致：已登录、红心歌单是 91、含 2 的批次被 524 拒绝
    fn mixed_batch(extra: impl Fn(&Call) -> Option<Value> + Send + Sync + 'static) -> MockApi {
        MockApi::new(true, move |call| {
            extra(call).or_else(|| match call {
                Call::Add { ids, .. } if ids.contains(&2) => Some(rejected_524()),
                _ => None,
            })
        })
    }

    struct ScriptedSink<F> {
        calls: Vec<Vec<u64>>,
        pauses: Vec<u128>,
        respond: F,
    }

    impl<F: FnMut(&[u64], usize) -> AddOutcome + Send> BatchSink for ScriptedSink<F> {
        async fn add(&mut self, ids: &[u64]) -> AddOutcome {
            self.calls.push(ids.to_vec());
            (self.respond)(ids, self.calls.len())
        }

        async fn pause(&mut self, delay: Duration) {
            self.pauses.push(delay.as_millis());
        }
    }

    async fn run_batches(
        ids: &[u64],
        batch_size: usize,
        respond: impl FnMut(&[u64], usize) -> AddOutcome + Send,
    ) -> (BatchAddResult, Vec<Vec<u64>>, Vec<u128>) {
        let mut sink = ScriptedSink {
            calls: Vec::new(),
            pauses: Vec::new(),
            respond,
        };
        let result = add_in_batches(&mut sink, ids, batch_size).await;
        (result, sink.calls, sink.pauses)
    }

    fn rejected_ids(result: &BatchAddResult) -> Vec<u64> {
        result.rejections.iter().map(|(id, _)| *id).collect()
    }

    #[test]
    fn add_params_carry_the_batch_fields_used_by_manipulate_tracks() {
        let params = playlist_add_tracks_params(88, &[1, 2, 2, 0, 3], None).unwrap();
        assert_eq!(
            params,
            json!({"op": "add", "pid": "88", "id": "88", "tracks": "1,2,3", "trackIds": "[1,2,3]", "imme": "true"})
        );
        let verified =
            playlist_add_tracks_params(88, &[3388734818, 3381878429], Some("test-check-token"))
                .unwrap();
        assert_eq!(verified["tracks"], "3388734818,3381878429");
        assert_eq!(verified["trackIds"], "[3388734818,3381878429]");
        assert_eq!(verified["checkToken"], "test-check-token");
        let blank = playlist_add_tracks_params(88, &[5], Some(" ")).unwrap();
        assert!(blank.get("checkToken").is_none());
    }

    #[test]
    fn add_params_reject_a_missing_playlist_or_song() {
        for (playlist, ids, message) in [
            (0, vec![1], "playlistId must be positive"),
            (88, vec![], "songIds must not be empty"),
            (88, vec![0], "songIds must contain a positive id"),
        ] {
            let error = playlist_add_tracks_params(playlist, &ids, None).unwrap_err();
            assert!(error.to_string().contains(message), "{error}");
        }
    }

    #[tokio::test]
    async fn rejected_chunks_are_split_while_the_remaining_songs_keep_syncing() {
        let bad = rejection(500, Some("bad song"));
        let expected = bad.clone();
        let (result, calls, _) = run_batches(&[1, 2, 3, 4, 5], 4, move |ids, _| {
            if ids.contains(&3) {
                bad.clone()
            } else {
                AddOutcome::Ok
            }
        })
        .await;
        assert_eq!(result.added, vec![1, 2, 4, 5]);
        assert_eq!(result.failed, vec![3]);
        let AddOutcome::Rejected(expected) = expected else {
            unreachable!()
        };
        assert_eq!(result.rejections, vec![(3, expected)]);
        assert_eq!(
            calls,
            vec![
                vec![1, 2, 3, 4],
                vec![1, 2],
                vec![3, 4],
                vec![3],
                vec![4],
                vec![5]
            ]
        );
    }

    #[tokio::test]
    async fn invalid_duplicate_and_empty_ids_are_never_submitted() {
        let (result, calls, _) = run_batches(&[0, 6, 6, 7], 50, |_, _| AddOutcome::Ok).await;
        assert_eq!(result.added, vec![6, 7]);
        assert_eq!(calls, vec![vec![6, 7]]);
        for ids in [vec![], vec![0]] {
            let (result, calls, _) = run_batches(&ids, 50, |_, _| unreachable!()).await;
            assert_eq!(result, BatchAddResult::default());
            assert!(calls.is_empty());
        }
    }

    #[tokio::test]
    #[should_panic(expected = "batch size must be positive")]
    async fn a_zero_batch_size_is_rejected_before_submitting() {
        run_batches(&[1], 0, |_, _| unreachable!()).await;
    }

    #[tokio::test]
    async fn request_failures_back_off_and_retry_the_same_batch_without_splitting() {
        let (result, calls, pauses) = run_batches(&[1, 2, 3], 2, |_, call| {
            if call == 1 {
                AddOutcome::failed_request(Some("request failed".into()))
            } else {
                AddOutcome::Ok
            }
        })
        .await;
        assert_eq!(result.added, vec![1, 2, 3]);
        assert!(result.failed.is_empty());
        assert_eq!(calls, vec![vec![1, 2], vec![1, 2], vec![3]]);
        assert_eq!(pauses, vec![1000]);
    }

    #[tokio::test]
    async fn login_failures_reject_the_whole_batch_without_splitting() {
        for code in [301, 401] {
            let (result, calls, _) =
                run_batches(&[1, 2, 3, 4], 50, |_, _| rejection(code, None)).await;
            assert_eq!(calls, vec![vec![1, 2, 3, 4]]);
            assert!(result.added.is_empty());
            assert_eq!(result.failed, vec![1, 2, 3, 4]);
            assert_eq!(rejected_ids(&result), vec![1, 2, 3, 4]);
        }
    }

    #[tokio::test]
    async fn verification_rejections_are_isolated_inside_a_mixed_batch() {
        let (result, calls, _) = run_batches(&(1..=14).collect::<Vec<_>>(), 50, |ids, _| {
            if ids.contains(&4) || ids.contains(&9) {
                rejection(524, Some(REJECTED_MESSAGE))
            } else {
                AddOutcome::Ok
            }
        })
        .await;
        let mut added = result.added.clone();
        added.sort_unstable();
        assert_eq!(
            added,
            (1..=14)
                .filter(|id| *id != 4 && *id != 9)
                .collect::<Vec<_>>()
        );
        assert_eq!(result.failed, vec![4, 9]);
        assert!(calls.contains(&vec![4]) && calls.contains(&vec![9]));
    }

    #[tokio::test]
    async fn a_few_rejected_songs_do_not_block_healthy_ones_within_a_linear_bound() {
        let rejected = [1, 26, 51, 76];
        let (result, calls, _) = run_batches(&(1..=88).collect::<Vec<_>>(), 50, |ids, _| {
            if ids.iter().any(|id| rejected.contains(id)) {
                rejection(524, None)
            } else {
                AddOutcome::Ok
            }
        })
        .await;
        assert_eq!(result.added.len(), 84);
        assert_eq!(result.failed, rejected.to_vec());
        assert!(calls.len() <= 88 * 2 - 2);
    }

    #[tokio::test]
    async fn persistent_rejections_try_every_song_within_a_linear_bound() {
        let ids: Vec<u64> = (1..=200).collect();
        for code in [500, 524] {
            let (result, calls, _) = run_batches(&ids, 50, |_, _| rejection(code, None)).await;
            assert!(result.added.is_empty());
            assert_eq!(result.failed, ids);
            assert_eq!(rejected_ids(&result), ids);
            let singles: Vec<u64> = calls
                .iter()
                .filter(|call| call.len() == 1)
                .map(|call| call[0])
                .collect();
            assert_eq!(singles, ids);
            assert!(calls.len() <= ids.len() * 2 - 4);
        }
    }

    #[tokio::test]
    async fn a_fully_rejected_batch_keeps_the_next_healthy_batch() {
        let (result, calls, _) = run_batches(&(1..=100).collect::<Vec<_>>(), 50, |ids, _| {
            if ids.iter().any(|id| *id <= 50) {
                rejection(524, None)
            } else {
                AddOutcome::Ok
            }
        })
        .await;
        assert_eq!(result.added, (51..=100).collect::<Vec<_>>());
        assert_eq!(result.failed, (1..=50).collect::<Vec<_>>());
        assert_eq!(calls.last().unwrap(), &(51..=100).collect::<Vec<_>>());
        assert!(calls.len() <= 100);
    }

    #[tokio::test]
    async fn rate_limits_back_off_exponentially_and_stop_the_remaining_batches() {
        let (result, calls, pauses) = run_batches(&(1..=6).collect::<Vec<_>>(), 2, |_, _| {
            AddOutcome::Transient {
                code: 405,
                message: Some("too fast".into()),
            }
        })
        .await;
        assert_eq!(calls, vec![vec![1, 2]; 4]);
        assert_eq!(pauses, vec![1000, 2000, 4000]);
        assert!(result.added.is_empty());
        assert_eq!(result.failed, (1..=6).collect::<Vec<_>>());
        assert!(result.rejections.is_empty());
    }

    #[test]
    fn a_rejection_without_a_server_message_still_explains_its_code() {
        let reason = |message: Option<&str>| {
            Rejection {
                code: 524,
                message: message.map(str::to_owned),
            }
            .reason()
        };
        assert_eq!(reason(None), "code 524");
        assert_eq!(reason(Some("no copyright")), "no copyright");
    }

    #[tokio::test]
    async fn failed_songs_are_resolved_in_batches_and_only_confirmed_unknown_ids_are_skipped() {
        let calls = Mutex::new(Vec::new());
        let (unresolved, unsupported) = classify_failures(&(1..=7).collect::<Vec<_>>(), 3, |ids| {
            calls.lock().push(ids.clone());
            std::future::ready(Some(ids.into_iter().filter(|id| id % 2 == 1).collect()))
        })
        .await;
        assert_eq!(unresolved, vec![1, 3, 5, 7]);
        assert_eq!(unsupported, 3);
        assert_eq!(
            calls.into_inner(),
            vec![vec![1, 2, 3], vec![4, 5, 6], vec![7]]
        );
        let (unresolved, unsupported) =
            classify_failures(&[1, 2, 3, 4], 3, |_| std::future::ready(None)).await;
        assert_eq!(unresolved, vec![1, 2, 3, 4]);
        assert_eq!(unsupported, 0);
    }

    #[test]
    fn add_responses_keep_the_server_reason_and_treat_throttling_as_transient() {
        assert_eq!(parse_add_outcome(&ok()), AddOutcome::Ok);
        assert_eq!(
            parse_add_outcome(&json!({"code": 524, "message": "no copyright"})),
            rejection(524, Some("no copyright"))
        );
        assert_eq!(
            parse_add_outcome(&json!({"code": 405, "msg": "too fast"})),
            AddOutcome::Transient {
                code: 405,
                message: Some("too fast".into())
            }
        );
        assert_eq!(
            parse_add_outcome(&json!({"code": -462, "message": " "})),
            AddOutcome::Transient {
                code: -462,
                message: None
            }
        );
        assert_eq!(
            parse_add_outcome(&json!({})),
            AddOutcome::failed_request(None)
        );
        assert_eq!(parse_add_outcome(&code(500)), rejection(500, None));
    }

    #[tokio::test]
    async fn the_snapshot_retries_one_logged_in_301_and_accepts_a_confirmed_empty_playlist() {
        let replies = seq([code(301), playlist(&[])]);
        let api = MockApi::new(true, move |call| {
            matches!(call, Call::PlaylistDetail(91)).then(|| replies.next())
        });
        assert!(playlist_snapshot(&api, 91).await.is_some());
        assert_eq!(
            api.calls(),
            vec![
                Call::PlaylistDetail(91),
                Call::Ensure,
                Call::PlaylistDetail(91)
            ]
        );
        let api = MockApi::new(true, |call| {
            matches!(call, Call::PlaylistDetail(_)).then(|| code(301))
        });
        assert!(playlist_snapshot(&api, 91).await.is_none());
        assert_eq!(api.count(|call| *call == Call::PlaylistDetail(91)), 2);
        let api = MockApi::new(false, |call| {
            matches!(call, Call::PlaylistDetail(_)).then(|| code(301))
        });
        assert!(playlist_snapshot(&api, 91).await.is_none());
        assert_eq!(api.calls(), vec![Call::PlaylistDetail(91)]);
    }

    #[tokio::test]
    async fn failed_or_incomplete_playlists_cannot_be_compared_as_empty() {
        for reply in [
            fail("invalid"),
            code(500),
            json!({"code": 200, "playlist": {"trackIds": [], "trackCount": 2}}),
            json!({"code": 200, "playlist": {"trackIds": [{"id": 7}], "trackCount": 2}}),
            json!({"code": 200, "playlist": {"trackIds": [{"id": 7}, {"id": 7}], "trackCount": 2}}),
            json!({"code": 200, "playlist": {"trackIds": [{"id": 7}, {"id": 0}], "trackCount": 2}}),
        ] {
            let label = reply.to_string();
            let api = MockApi::new(true, move |call| {
                matches!(call, Call::PlaylistDetail(_)).then(|| reply.clone())
            });
            assert!(playlist_snapshot(&api, 91).await.is_none(), "{label}");
        }
        // 声明的曲目数偏小不影响：列出的 id 已经够数
        let api = MockApi::new(true, |call| {
            matches!(call, Call::PlaylistDetail(_)).then(
                || json!({"code": 200, "playlist": {"trackIds": [{"id": 7}, {"id": 8}], "trackCount": 1}}),
            )
        });
        assert_eq!(
            playlist_snapshot(&api, 91).await.unwrap().track_ids.len(),
            2
        );
    }

    #[tokio::test]
    async fn a_partial_track_id_list_never_lets_a_same_song_duplicate_through() {
        // 歌单声明 2 首却只列出 7，漏掉的可能正是与待同步的 1 同一录音的 99
        let api = MockApi::new(true, |call| {
            matches!(call, Call::PlaylistDetail(_)).then(
                || json!({"code": 200, "playlist": {"trackIds": [{"id": 7}], "trackCount": 2}}),
            )
        });
        let result = sync_songs(&api, Some(91).into(), &[named(1, "song-99")]).await;
        assert_eq!(result.message, Some(NeteaseSyncMessage::CompareFailed));
        assert!(api.adds().is_empty());
    }

    #[tokio::test]
    async fn a_fingerprint_page_missing_requested_songs_abandons_the_comparison() {
        // 详情 200 却只回了 7，认不出 99 与待同步的 1 是同一录音，不能写入 1
        let api = MockApi::new(true, |call| match call {
            Call::PlaylistDetail(_) => Some(playlist(&[7, 99])),
            Call::SongDetail(ids) if *ids == [7, 99] => Some(details(&[7])),
            _ => None,
        });
        assert!(playlist_snapshot(&api, 91).await.is_none());
        let result = sync_songs(&api, Some(91).into(), &[named(1, "song-99")]).await;
        assert_eq!(result.message, Some(NeteaseSyncMessage::CompareFailed));
        assert!(api.adds().is_empty());
    }

    #[tokio::test]
    async fn a_missing_fingerprint_page_abandons_the_comparison() {
        let first_page: Vec<u64> = (1..=300).collect();
        for reply in [fail("first page timed out"), code(500), ok()] {
            let page = first_page.clone();
            let api = MockApi::new(true, move |call| match call {
                Call::PlaylistDetail(_) => Some(playlist(&(1..=301).collect::<Vec<_>>())),
                Call::SongDetail(ids) if *ids == page => Some(reply.clone()),
                _ => None,
            });
            assert!(playlist_snapshot(&api, 91).await.is_none());
        }
        let api = MockApi::new(true, |call| {
            matches!(call, Call::PlaylistDetail(_))
                .then(|| playlist(&(1..=301).collect::<Vec<_>>()))
        });
        let snapshot = playlist_snapshot(&api, 91).await.unwrap();
        assert_eq!(snapshot.track_ids.len(), 301);
        assert_eq!(snapshot.fingerprints.len(), 301);
    }

    #[tokio::test]
    async fn a_fingerprint_page_301_is_retried_once_before_comparing() {
        let replies = seq([code(301), details(&[99])]);
        let api = MockApi::new(true, move |call| match call {
            Call::PlaylistDetail(_) => Some(playlist(&[99])),
            Call::SongDetail(_) => Some(replies.next()),
            _ => None,
        });
        let snapshot = playlist_snapshot(&api, 91).await.unwrap();
        assert_eq!(
            snapshot.fingerprints,
            HashSet::from(["song99|artist|0".to_string()])
        );
        assert_eq!(api.count(|call| *call == Call::Ensure), 1);
    }

    #[tokio::test]
    async fn an_unreadable_fingerprint_never_lets_a_same_song_duplicate_through() {
        // 目标歌单已有 99，待同步的 1 与它歌名、歌手和时长相同；99 的详情超时时不能写入 1
        let api = MockApi::new(true, |call| match call {
            Call::PlaylistDetail(_) => Some(playlist(&[99])),
            Call::SongDetail(ids) if *ids == [99] => Some(fail("detail timed out")),
            _ => None,
        });
        let result = sync_songs(&api, Some(91).into(), &[named(1, "song-99")]).await;
        assert_eq!(result.message, Some(NeteaseSyncMessage::CompareFailed));
        assert_eq!((result.added, result.failed), (0, 0));
        assert!(api.adds().is_empty());
    }

    #[tokio::test]
    async fn liked_resolution_retries_once_and_keeps_failures_unknown() {
        let replies = seq([code(301), liked(91)]);
        let api = MockApi::new(true, move |call| {
            matches!(call, Call::Liked).then(|| replies.next())
        });
        assert_eq!(resolve_liked_playlist(&api).await, Some(Some(91)));
        assert_eq!(api.calls(), vec![Call::Liked, Call::Ensure, Call::Liked]);

        let api = MockApi::new(true, |call| matches!(call, Call::Liked).then(|| code(301)));
        assert_eq!(resolve_liked_playlist(&api).await, None);
        assert_eq!(api.count(|call| *call == Call::Liked), 2);

        let api = MockApi::new(false, |call| matches!(call, Call::Liked).then(|| code(301)));
        assert_eq!(resolve_liked_playlist(&api).await, None);
        assert_eq!(api.calls(), vec![Call::Liked]);

        let api = MockApi::new(true, |call| {
            matches!(call, Call::Liked).then(|| fail("offline"))
        });
        assert_eq!(resolve_liked_playlist(&api).await, None);
        let api = MockApi::new(true, |call| matches!(call, Call::Liked).then(no_liked));
        assert_eq!(resolve_liked_playlist(&api).await, Some(None));
    }

    #[tokio::test]
    async fn song_resolution_separates_failed_lookups_from_confirmed_unknown_ids() {
        let replies = seq([fail("invalid"), json!({"code": 200, "songs": []})]);
        let api = MockApi::new(true, move |call| {
            matches!(call, Call::SongDetail(_)).then(|| replies.next())
        });
        assert_eq!(resolvable_song_ids(&api, &[1]).await, None);
        assert_eq!(resolvable_song_ids(&api, &[1]).await, Some(HashSet::new()));
        assert_eq!(resolvable_song_ids(&api, &[]).await, Some(HashSet::new()));

        let api = MockApi::new(true, |call| {
            matches!(call, Call::SongDetail(_)).then(|| code(301))
        });
        assert_eq!(resolvable_song_ids(&api, &[1]).await, None);
        assert_eq!(api.count(|call| matches!(call, Call::SongDetail(_))), 2);

        let replies = seq([code(301), details(&[1])]);
        let api = MockApi::new(true, move |call| {
            matches!(call, Call::SongDetail(_)).then(|| replies.next())
        });
        assert_eq!(
            resolvable_song_ids(&api, &[1]).await,
            Some(HashSet::from([1]))
        );

        let api = MockApi::new(false, |call| {
            matches!(call, Call::SongDetail(_)).then(|| code(301))
        });
        assert_eq!(resolvable_song_ids(&api, &[1]).await, None);
        assert_eq!(api.calls(), vec![Call::SongDetail(vec![1])]);
    }

    #[tokio::test]
    async fn candidate_validation_keeps_unknown_rows_but_drops_confirmed_unknown_ids() {
        let replies = seq([fail("invalid"), details(&[1])]);
        let api = MockApi::new(true, move |call| {
            matches!(call, Call::SongDetail(_)).then(|| replies.next())
        });
        let summary = local_candidates(&songs([2, 1]));
        let unknown = validate_candidates(&api, summary.clone()).await;
        assert_eq!(unknown.candidates.len(), 2);
        assert_eq!(unknown.skipped_unsupported, 0);
        let confirmed = validate_candidates(&api, summary).await;
        assert_eq!(
            confirmed
                .candidates
                .iter()
                .map(|candidate| candidate.netease_id)
                .collect::<Vec<_>>(),
            vec![1]
        );
        assert_eq!((confirmed.skipped_unsupported, confirmed.supported), (1, 1));
    }

    #[tokio::test]
    async fn plain_insertion_retries_one_logged_in_301_and_reports_failures_as_transient() {
        let replies = seq([code(301), ok()]);
        let api = MockApi::new(true, move |call| {
            matches!(call, Call::Add { .. }).then(|| replies.next())
        });
        let mut session = AddSession::new(&api, 91, api.account());
        assert_eq!(session.add(&[1, 2]).await, AddOutcome::Ok);
        assert_eq!(api.count(|call| matches!(call, Call::Add { .. })), 2);
        assert_eq!(api.count(|call| *call == Call::Ensure), 1);

        let api = MockApi::new(true, |call| {
            matches!(call, Call::Add { .. }).then(|| fail("offline"))
        });
        let mut session = AddSession::new(&api, 91, api.account());
        assert!(session.add(&[1, 2]).await.is_transient());
    }

    #[tokio::test]
    async fn reconciliation_recovers_failed_songs_that_reached_the_playlist() {
        let api = MockApi::new(true, |_| None);
        let done = BatchAddResult {
            added: vec![2, 1],
            ..BatchAddResult::default()
        };
        assert_eq!(reconcile(&api, 91, done.clone()).await, done);
        assert!(api.calls().is_empty());

        let unreachable = MockApi::new(true, |call| {
            matches!(call, Call::PlaylistDetail(_)).then(|| fail("invalid"))
        });
        let failed = BatchAddResult {
            added: vec![2],
            failed: vec![3, 1],
            rejections: Vec::new(),
        };
        assert_eq!(reconcile(&unreachable, 91, failed.clone()).await, failed);

        let api = MockApi::new(true, |call| match call {
            Call::PlaylistDetail(_) => Some(playlist(&[1])),
            Call::SongDetail(_) => Some(json!({"code": 200, "songs": []})),
            _ => None,
        });
        let rejected = Rejection {
            code: 524,
            message: Some("no copyright".into()),
        };
        let result = BatchAddResult {
            added: Vec::new(),
            failed: vec![1, 2],
            rejections: vec![(1, rejected.clone()), (2, rejected.clone())],
        };
        let reconciled = reconcile(&api, 91, result).await;
        assert_eq!(reconciled.added, vec![1]);
        assert_eq!(reconciled.failed, vec![2]);
        assert_eq!(reconciled.rejections, vec![(2, rejected)]);
        assert_eq!(api.count(|call| matches!(call, Call::SongDetail(_))), 0);
    }

    #[tokio::test]
    async fn a_playlist_detail_without_a_playlist_is_a_failed_comparison() {
        let api = MockApi::new(true, |call| {
            matches!(call, Call::PlaylistDetail(_)).then(ok)
        });
        assert!(playlist_snapshot(&api, 91).await.is_none());
        let result = sync_songs(&api, Some(91).into(), &songs([1])).await;
        assert_eq!(result.message, Some(NeteaseSyncMessage::CompareFailed));
        assert!(api.adds().is_empty());
    }

    #[tokio::test]
    async fn a_liked_single_song_524_falls_back_to_like_without_losing_healthy_songs() {
        for target in [None, Some(91)] {
            let api = mixed_batch(|_| None);
            let result = sync_songs(&api, target.into(), &songs([1, 2])).await;
            assert_eq!((result.added, result.failed), (2, 0));
            assert!(result.rejected_song_ids.is_empty());
            assert_eq!(result.rejection_message, None);
            assert_eq!(result.target_playlist_id, Some(91));
            assert_eq!(api.count(|call| *call == Call::Like(2)), 1);
            assert_eq!(api.count(|call| *call == Call::Like(1)), 0);
        }
    }

    #[tokio::test]
    async fn the_liked_identity_is_resolved_once_for_several_fallbacks() {
        let api = mixed_batch(|call| matches!(call, Call::Add { .. }).then(rejected_524));
        let result = sync_songs(&api, Some(91).into(), &songs([1, 2])).await;
        assert_eq!((result.added, result.failed), (2, 0));
        assert_eq!(api.count(|call| *call == Call::Liked), 1);
        assert_eq!(api.count(|call| matches!(call, Call::Like(_))), 2);
    }

    #[tokio::test]
    async fn an_unconfirmed_identity_is_looked_up_again_for_a_later_song() {
        for identities in [
            vec![code(503), liked(91)],
            vec![code(301), code(301), liked(91)],
        ] {
            let lookups = identities.len();
            let replies = seq(identities);
            let api = mixed_batch(move |call| match call {
                Call::Add { .. } => Some(rejected_524()),
                Call::Liked => Some(replies.next()),
                _ => None,
            });
            let result = sync_songs(&api, Some(91).into(), &songs([1, 2])).await;
            assert_eq!((result.added, result.failed), (1, 1));
            assert_eq!(result.rejected_song_ids, vec![1]);
            assert_eq!(api.count(|call| *call == Call::Liked), lookups);
            assert_eq!(api.count(|call| *call == Call::Like(1)), 0);
            assert_eq!(api.count(|call| *call == Call::Like(2)), 1);
        }
    }

    #[tokio::test]
    async fn a_confirmed_absent_or_different_liked_playlist_is_cached_without_liking() {
        let not_liked = json!({"code": 200, "playlist": [{"id": 91, "specialType": 0, "creator": {"userId": UID}}]});
        for identity in [no_liked(), liked(92), not_liked] {
            let api = mixed_batch(move |call| match call {
                Call::Add { .. } => Some(rejected_524()),
                Call::Liked => Some(identity.clone()),
                _ => None,
            });
            let result = sync_songs(&api, Some(91).into(), &songs([1, 2])).await;
            assert_eq!((result.added, result.failed), (0, 2));
            assert_eq!(result.rejected_song_ids, vec![1, 2]);
            assert_eq!(api.count(|call| *call == Call::Liked), 1);
            assert_eq!(api.count(|call| matches!(call, Call::Like(_))), 0);
        }
    }

    #[tokio::test]
    async fn an_ordinary_or_unconfirmed_playlist_never_falls_back_to_liking() {
        for identity in [liked(92), code(404), code(301)] {
            let api =
                mixed_batch(move |call| matches!(call, Call::Liked).then(|| identity.clone()));
            let result = sync_songs(&api, Some(91).into(), &songs([1, 2])).await;
            assert_eq!((result.added, result.failed), (1, 1));
            assert_eq!(result.rejected_song_ids, vec![2]);
            assert_eq!(result.rejection_message.as_deref(), Some(REJECTED_MESSAGE));
            assert_eq!(api.count(|call| matches!(call, Call::Like(_))), 0);
        }
    }

    #[tokio::test]
    async fn switching_accounts_while_resolving_the_identity_never_likes_in_the_new_account() {
        let account = Arc::new(Mutex::new(Some("account-a".to_string())));
        let switch = account.clone();
        let api = MockApi::with_account(true, account, move |call| match call {
            Call::Add { ids, .. } if ids.contains(&2) => Some(rejected_524()),
            Call::Liked => {
                *switch.lock() = Some("account-b".into());
                Some(liked(91))
            }
            _ => None,
        });
        let result = sync_songs(&api, Some(91).into(), &songs([1, 2])).await;
        assert_eq!((result.added, result.failed), (1, 1));
        assert_eq!(result.rejected_song_ids, vec![2]);
        assert_eq!(result.rejection_message.as_deref(), Some("code 301"));
        assert_eq!(api.count(|call| matches!(call, Call::Like(_))), 0);
    }

    #[tokio::test]
    async fn a_rejected_like_keeps_the_song_rejected_with_the_actual_reason() {
        for (reply, reason) in [
            (rejected_524(), REJECTED_MESSAGE),
            (
                json!({"code": 401, "message": "not authorized"}),
                "not authorized",
            ),
        ] {
            let api = mixed_batch(move |call| matches!(call, Call::Like(2)).then(|| reply.clone()));
            let result = sync_songs(&api, Some(91).into(), &songs([1, 2])).await;
            assert_eq!((result.added, result.failed), (1, 1));
            assert_eq!(result.rejected_song_ids, vec![2]);
            assert_eq!(result.rejection_message.as_deref(), Some(reason));
            assert_eq!(api.count(|call| *call == Call::Like(2)), 1);
            assert!(api.pauses().is_empty());
        }
    }

    #[tokio::test]
    async fn a_temporary_like_outage_backs_off_and_recovers() {
        let replies = seq([fail("temporary outage"), ok()]);
        let api = mixed_batch(move |call| matches!(call, Call::Like(2)).then(|| replies.next()));
        let result = sync_songs(&api, Some(91).into(), &songs([1, 2])).await;
        assert_eq!((result.added, result.failed), (2, 0));
        assert_eq!(api.pauses(), vec![1000]);
        assert_eq!(api.count(|call| *call == Call::Like(2)), 2);
        assert_eq!(api.count(|call| *call == Call::Liked), 1);
    }

    #[tokio::test]
    async fn persistent_like_outages_leave_sibling_ranges_and_later_batches_available() {
        // 请求失败、响应缺 code、限流三种都算暂时不可用
        for reply in [fail("persistent outage"), json!({}), code(503)] {
            let api = MockApi::new(true, move |call| match call {
                Call::Add { ids, .. } if ids.contains(&1) => Some(rejected_524()),
                Call::Like(1) => Some(reply.clone()),
                _ => None,
            });
            let result = sync_songs(&api, Some(91).into(), &songs(1..=100)).await;
            assert_eq!((result.added, result.failed), (99, 1));
            assert_eq!(result.rejected_song_ids, vec![1]);
            assert_eq!(result.rejection_message.as_deref(), Some(REJECTED_MESSAGE));
            assert_eq!(api.pauses(), vec![1000, 2000, 4000]);
            assert_eq!(api.count(|call| *call == Call::Like(1)), 4);
            assert!(api.adds().contains(&((51..=100).collect::<Vec<_>>(), None)));
        }
    }

    #[tokio::test]
    async fn like_recovery_shares_one_retry_budget_across_songs() {
        let api = MockApi::new(true, |call| match call {
            Call::Add { ids, .. } if ids.iter().any(|id| *id <= 2) => Some(rejected_524()),
            Call::Like(_) => Some(code(503)),
            _ => None,
        });
        let result = sync_songs(&api, Some(91).into(), &songs([1, 2, 3])).await;
        assert_eq!((result.added, result.failed), (1, 2));
        assert_eq!(result.rejected_song_ids, vec![1, 2]);
        assert_eq!(api.pauses(), vec![1000, 2000, 4000]);
        assert_eq!(api.count(|call| *call == Call::Like(1)), 4);
        assert_eq!(api.count(|call| *call == Call::Like(2)), 1);
        assert!(api.adds().contains(&(vec![3], None)));
    }

    #[tokio::test]
    async fn switching_accounts_during_like_backoff_stops_the_retry() {
        let account = Arc::new(Mutex::new(Some("account-a".to_string())));
        let switch = account.clone();
        let api = MockApi::with_account(true, account, move |call| match call {
            Call::Add { ids, .. } if ids.contains(&2) => Some(rejected_524()),
            Call::Like(_) => Some(code(503)),
            Call::Pause(_) => {
                *switch.lock() = Some("account-b".into());
                None
            }
            _ => None,
        });
        let result = sync_songs(&api, Some(91).into(), &songs([1, 2])).await;
        assert_eq!((result.added, result.failed), (1, 1));
        assert_eq!(result.rejection_message.as_deref(), Some("code 301"));
        assert_eq!(api.pauses(), vec![1000]);
        assert_eq!(api.count(|call| matches!(call, Call::Like(_))), 1);
    }

    #[tokio::test]
    async fn the_like_fallback_retries_an_expired_session_once() {
        let replies = seq([code(301), ok()]);
        let api = mixed_batch(move |call| matches!(call, Call::Like(2)).then(|| replies.next()));
        let result = sync_songs(&api, Some(91).into(), &songs([1, 2])).await;
        assert_eq!((result.added, result.failed), (2, 0));
        assert_eq!(api.count(|call| *call == Call::Like(2)), 2);
        assert_eq!(api.count(|call| *call == Call::Ensure), 2);

        let api = mixed_batch(|call| matches!(call, Call::Like(2)).then(|| code(301)));
        let result = sync_songs(&api, Some(91).into(), &songs([1, 2])).await;
        assert_eq!((result.added, result.failed), (1, 1));
        assert_eq!(result.rejection_message.as_deref(), Some("code 301"));
        assert_eq!(api.count(|call| *call == Call::Like(2)), 2);
    }

    #[tokio::test]
    async fn other_single_song_errors_never_trigger_the_like_fallback() {
        let api = mixed_batch(|call| match call {
            Call::Add { ids, .. } if *ids == [2] => {
                Some(json!({"code": 500, "message": "rejected"}))
            }
            _ => None,
        });
        let result = sync_songs(&api, Some(91).into(), &songs([1, 2])).await;
        assert_eq!((result.added, result.failed), (1, 1));
        assert_eq!(result.rejection_message.as_deref(), Some("rejected"));
        assert_eq!(api.count(|call| *call == Call::Liked), 0);
        assert_eq!(api.count(|call| matches!(call, Call::Like(_))), 0);
    }

    fn verification_api(
        token: Value,
        verified: impl Fn(&[u64]) -> Value + Send + Sync + 'static,
    ) -> MockApi {
        MockApi::new(true, move |call| match call {
            Call::Token => Some(token.clone()),
            Call::Add {
                ids,
                token: Some(_),
                ..
            } => Some(verified(ids)),
            Call::Add { .. } => Some(rejected_524()),
            _ => None,
        })
    }

    const FIRST: [u64; 2] = [3388734818, 3381878429];
    const SECOND: [u64; 2] = [3388734819, 3381878430];

    #[tokio::test]
    async fn a_524_mints_one_token_and_later_batches_use_the_verified_channel() {
        let api = verification_api(json!("test-check-token"), |_| ok());
        let mut session = AddSession::new(&api, 91, api.account());
        assert_eq!(session.add(&FIRST).await, AddOutcome::Ok);
        assert_eq!(session.add(&SECOND).await, AddOutcome::Ok);
        let token = Some("test-check-token".to_string());
        assert_eq!(
            api.adds(),
            vec![
                (FIRST.to_vec(), None),
                (FIRST.to_vec(), token.clone()),
                (SECOND.to_vec(), token)
            ]
        );
        assert_eq!(api.count(|call| *call == Call::Token), 1);
    }

    #[tokio::test]
    async fn a_successful_plain_insertion_never_mints_a_token() {
        let api = MockApi::new(true, |_| None);
        let mut session = AddSession::new(&api, 91, api.account());
        assert_eq!(session.add(&FIRST).await, AddOutcome::Ok);
        assert_eq!(api.count(|call| *call == Call::Token), 0);
    }

    #[tokio::test]
    async fn an_unavailable_token_is_minted_once_and_keeps_the_original_rejection() {
        for token in [json!(""), fail("verification unavailable")] {
            let api = verification_api(token, |_| unreachable!());
            let mut session = AddSession::new(&api, 91, api.account());
            let rejected = rejection(524, Some(REJECTED_MESSAGE));
            assert_eq!(session.add(&FIRST).await, rejected);
            assert_eq!(session.add(&SECOND).await, rejected);
            assert_eq!(api.count(|call| *call == Call::Token), 1);
            assert_eq!(
                api.adds(),
                vec![(FIRST.to_vec(), None), (SECOND.to_vec(), None)]
            );
        }
    }

    #[tokio::test]
    async fn switching_accounts_while_minting_rejects_the_write_before_sending_it() {
        let account = Arc::new(Mutex::new(Some("account-a".to_string())));
        let switch = account.clone();
        let api = MockApi::with_account(true, account, move |call| match call {
            Call::Token => {
                *switch.lock() = Some("other-account".into());
                Some(json!("test-check-token"))
            }
            Call::Add { .. } => Some(rejected_524()),
            _ => None,
        });
        let mut session = AddSession::new(&api, 91, api.account());
        assert_eq!(session.add(&FIRST).await, rejection(301, None));
        assert_eq!(api.adds(), vec![(FIRST.to_vec(), None)]);
    }

    #[tokio::test]
    async fn an_expired_verified_session_is_refreshed_once_before_retrying_the_batch() {
        let replies = seq([code(301), ok()]);
        let api = verification_api(json!("test-check-token"), move |_| replies.next());
        let mut session = AddSession::new(&api, 91, api.account());
        assert_eq!(session.add(&FIRST).await, AddOutcome::Ok);
        let token = Some("test-check-token".to_string());
        assert_eq!(
            api.calls(),
            vec![
                Call::Add {
                    playlist: 91,
                    ids: FIRST.to_vec(),
                    token: None
                },
                Call::Token,
                Call::Add {
                    playlist: 91,
                    ids: FIRST.to_vec(),
                    token: token.clone()
                },
                Call::Ensure,
                Call::Add {
                    playlist: 91,
                    ids: FIRST.to_vec(),
                    token
                },
            ]
        );

        let api = verification_api(json!("test-check-token"), |_| code(301));
        let mut session = AddSession::new(&api, 91, api.account());
        assert_eq!(session.add(&FIRST).await, rejection(301, None));
        assert_eq!(api.count(|call| *call == Call::Ensure), 1);
        assert_eq!(api.adds().len(), 3);
    }

    #[tokio::test]
    async fn switching_accounts_during_the_verified_refresh_prevents_a_second_write() {
        let account = Arc::new(Mutex::new(Some("account-a".to_string())));
        let switch = account.clone();
        let api = MockApi::with_account(true, account, move |call| match call {
            Call::Token => Some(json!("test-check-token")),
            Call::Add { token: Some(_), .. } => Some(code(301)),
            Call::Add { .. } => Some(rejected_524()),
            Call::Ensure => {
                *switch.lock() = Some("other-account".into());
                None
            }
            _ => None,
        });
        let mut session = AddSession::new(&api, 91, api.account());
        assert_eq!(session.add(&FIRST).await, rejection(301, None));
        assert_eq!(api.adds().len(), 2);
    }

    #[tokio::test]
    async fn an_explicit_rejection_on_the_verified_channel_gives_the_plain_channel_a_chance() {
        let api = MockApi::new(true, |call| match call {
            Call::Token => Some(json!("test-check-token")),
            Call::Add {
                ids,
                token: Some(_),
                ..
            } if *ids == SECOND => Some(json!({"code": 403, "message": "token expired"})),
            Call::Add { token: Some(_), .. } => Some(ok()),
            Call::Add { ids, .. } if *ids == FIRST => Some(rejected_524()),
            _ => None,
        });
        let mut session = AddSession::new(&api, 91, api.account());
        assert_eq!(session.add(&FIRST).await, AddOutcome::Ok);
        assert_eq!(session.add(&SECOND).await, AddOutcome::Ok);
        let token = Some("test-check-token".to_string());
        assert_eq!(
            api.adds(),
            vec![
                (FIRST.to_vec(), None),
                (FIRST.to_vec(), token.clone()),
                (SECOND.to_vec(), token),
                (SECOND.to_vec(), None),
            ]
        );
        assert_eq!(api.count(|call| *call == Call::Token), 1);
    }

    #[tokio::test]
    async fn an_unknown_or_logged_out_verified_result_is_never_resent_on_the_plain_channel() {
        for reply in [fail("read timed out"), code(429), code(401)] {
            let api = MockApi::new(true, move |call| match call {
                Call::Token => Some(json!("test-check-token")),
                Call::Add {
                    ids,
                    token: Some(_),
                    ..
                } if *ids == SECOND => Some(reply.clone()),
                Call::Add { token: Some(_), .. } => Some(ok()),
                Call::Add { ids, .. } if *ids == FIRST => Some(rejected_524()),
                _ => None,
            });
            let mut session = AddSession::new(&api, 91, api.account());
            assert_eq!(session.add(&FIRST).await, AddOutcome::Ok);
            assert_ne!(session.add(&SECOND).await, AddOutcome::Ok);
            assert_eq!(
                api.adds()
                    .iter()
                    .filter(|(ids, token)| *ids == SECOND && token.is_none())
                    .count(),
                0
            );
        }
    }

    #[tokio::test]
    async fn a_batch_retried_after_an_unknown_first_verified_result_stays_on_the_verified_channel()
    {
        // 首次带令牌的写已发出但读响应超时，退避后重发同一批仍要带令牌
        let replies = seq([fail("read timed out"), ok()]);
        let api = verification_api(json!("test-check-token"), move |_| replies.next());
        let mut session = AddSession::new(&api, 91, api.account());
        let result = add_in_batches(&mut session, &FIRST, ADD_BATCH_SIZE).await;
        assert_eq!(result.added, FIRST.to_vec());
        assert!(result.failed.is_empty());
        let token = Some("test-check-token".to_string());
        assert_eq!(
            api.adds(),
            vec![
                (FIRST.to_vec(), None),
                (FIRST.to_vec(), token.clone()),
                (FIRST.to_vec(), token)
            ]
        );
        assert_eq!(api.pauses(), vec![1000]);
        assert_eq!(api.count(|call| *call == Call::Token), 1);
    }

    #[tokio::test]
    async fn a_rejected_verification_leaves_later_batches_on_the_plain_channel() {
        for verified_code in [524, 403] {
            let api = MockApi::new(true, move |call| match call {
                Call::Token => Some(json!("test-check-token")),
                Call::Add { token: Some(_), .. } => {
                    Some(json!({"code": verified_code, "message": "verification rejected"}))
                }
                Call::Add { ids, .. } if *ids == FIRST => Some(rejected_524()),
                _ => None,
            });
            let mut session = AddSession::new(&api, 91, api.account());
            assert_eq!(
                session.add(&FIRST).await,
                rejection(verified_code, Some("verification rejected"))
            );
            assert_eq!(session.add(&SECOND).await, AddOutcome::Ok);
            assert_eq!(api.count(|call| *call == Call::Token), 1);
            assert_eq!(
                api.adds()
                    .iter()
                    .filter(|(_, token)| token.is_some())
                    .count(),
                1
            );
        }
    }

    #[tokio::test]
    async fn plans_report_why_nothing_can_be_compared_before_any_request() {
        let api = MockApi::new(false, |_| None);
        let invalid = prepare_plan(&api, SyncTarget::Playlist(0), &songs([1]))
            .await
            .plan;
        assert_eq!(invalid.message, Some(NeteaseSyncMessage::CompareFailed));
        assert!(!invalid.compare_succeeded);
        let empty = prepare_plan(&api, SyncTarget::Liked, &[]).await.plan;
        assert_eq!(empty.message, Some(NeteaseSyncMessage::EmptySongs));
        let local = prepare_plan(&api, SyncTarget::Liked, &[unsupported()])
            .await
            .plan;
        assert_eq!(local.message, Some(NeteaseSyncMessage::NoSupportedSongs));
        assert_eq!(local.skipped_unsupported, 1);
        let logged_out = prepare_plan(&api, SyncTarget::Playlist(91), &songs([1]))
            .await
            .plan;
        assert_eq!(logged_out.message, Some(NeteaseSyncMessage::LoginRequired));
        assert_eq!(logged_out.supported_songs, 1);
        assert!(api.calls().is_empty());
    }

    #[tokio::test]
    async fn the_plan_filters_remote_ids_and_fingerprints_without_reordering() {
        let api = MockApi::new(true, |call| match call {
            Call::PlaylistDetail(91) => Some(playlist(&[99])),
            Call::SongDetail(ids) if *ids == [99] => Some(json!({"code": 200, "songs": [
                {"id": 99, "name": "original", "ar": [{"name": "artist"}], "dt": 1000}
            ]})),
            _ => None,
        });
        let input = vec![
            named(1, "original"),
            named(99, "different title"),
            named(3, "first pending"),
            named(2, "second pending"),
        ];
        let validated = CandidateSummary {
            skipped_unsupported: 2,
            skipped_existing: 1,
            ..local_candidates(&input)
        };
        let plan = compare_with_playlist(&api, 91, 7, validated).await.plan;
        assert!(plan.compare_succeeded);
        assert_eq!(plan.pending, vec![2, 3]);
        assert_eq!(
            (
                plan.skipped_existing,
                plan.skipped_unsupported,
                plan.supported_songs,
                plan.total_songs
            ),
            (3, 2, 4, 7)
        );
        assert_eq!(plan.message, None);

        let api = MockApi::new(true, |call| {
            matches!(call, Call::PlaylistDetail(_)).then(|| playlist(&[1]))
        });
        let plan = compare_with_playlist(&api, 91, 1, local_candidates(&songs([1])))
            .await
            .plan;
        assert!(plan.pending.is_empty());
        assert_eq!(plan.skipped_existing, 1);
        assert_eq!(plan.message, Some(NeteaseSyncMessage::AllSynced));
    }

    #[tokio::test]
    async fn a_failed_comparison_never_uploads_and_keeps_the_counts() {
        let api = MockApi::new(true, |call| {
            matches!(call, Call::PlaylistDetail(_)).then(|| fail("invalid"))
        });
        let input = vec![song(1), named(1, "duplicate"), unsupported()];
        let result = sync_songs(&api, Some(91).into(), &input).await;
        assert_eq!(
            (
                result.total_songs,
                result.supported_songs,
                result.skipped_existing,
                result.skipped_unsupported
            ),
            (3, 1, 1, 1)
        );
        assert_eq!((result.added, result.failed), (0, 0));
        assert_eq!(result.target_playlist_id, Some(91));
        assert_eq!(result.message, Some(NeteaseSyncMessage::CompareFailed));
        assert!(api.adds().is_empty());
    }

    #[tokio::test]
    async fn a_failed_insertion_found_in_the_playlist_counts_as_added() {
        let replies = seq([playlist(&[]), playlist(&[1])]);
        let api = MockApi::new(true, move |call| match call {
            Call::PlaylistDetail(_) => Some(replies.next()),
            Call::Add { .. } => Some(code(500)),
            _ => None,
        });
        let result = sync_songs(&api, Some(91).into(), &songs([1])).await;
        assert_eq!((result.added, result.failed), (1, 0));
        assert_eq!(
            (result.skipped_unsupported, result.skipped_existing),
            (0, 0)
        );
        assert_eq!(api.adds().len(), 1);
    }

    #[tokio::test]
    async fn an_unknown_failed_insertion_stays_failed_after_network_errors() {
        let detail = seq([details(&[1]), fail("invalid")]);
        let snapshot = seq([playlist(&[]), fail("reconciliation failed")]);
        let api = MockApi::new(true, move |call| match call {
            Call::SongDetail(_) => Some(detail.next()),
            Call::PlaylistDetail(_) => Some(snapshot.next()),
            Call::Add { .. } => Some(fail("insertion failed")),
            _ => None,
        });
        let result = sync_songs(&api, Some(91).into(), &songs([1])).await;
        assert_eq!(
            (result.added, result.failed, result.skipped_unsupported),
            (0, 1, 0)
        );
        assert_eq!(result.supported_songs, 1);
        assert_eq!(api.pauses(), vec![1000, 2000, 4000]);
        assert!(result.rejected_song_ids.is_empty());
        assert_eq!(result.rejection_message, None);
        assert_eq!(api.adds().len(), 4);
    }

    #[tokio::test]
    async fn rejected_songs_are_reported_with_the_server_reason() {
        let api = MockApi::new(true, |call| match call {
            Call::Liked => Some(code(404)),
            Call::Add { .. } => Some(json!({"code": 524, "message": "no copyright"})),
            _ => None,
        });
        let result = sync_songs(&api, Some(91).into(), &songs([1, 2])).await;
        assert_eq!((result.added, result.failed), (0, 2));
        assert_eq!(result.rejected_song_ids, vec![1, 2]);
        assert_eq!(result.rejection_message.as_deref(), Some("no copyright"));
        assert_eq!(
            api.adds().iter().filter(|(ids, _)| *ids == [1, 2]).count(),
            1
        );
    }

    #[tokio::test]
    async fn empty_and_already_synced_results_keep_counts_messages_and_target() {
        let api = MockApi::new(false, |_| None);
        let empty = sync_songs(&api, Some(91).into(), &[]).await;
        assert_eq!((empty.total_songs, empty.added, empty.failed), (0, 0, 0));
        assert_eq!(empty.message, Some(NeteaseSyncMessage::EmptySongs));
        assert_eq!(empty.target_playlist_id, Some(91));
        let invalid = sync_songs(&api, Some(0).into(), &[]).await;
        assert_eq!(invalid.message, Some(NeteaseSyncMessage::CompareFailed));
        assert_eq!(invalid.target_playlist_id, None);
        assert!(api.calls().is_empty());

        let api = MockApi::new(true, |call| {
            matches!(call, Call::PlaylistDetail(_)).then(|| playlist(&[1]))
        });
        let synced = sync_songs(&api, Some(91).into(), &songs([1])).await;
        assert_eq!(
            (
                synced.total_songs,
                synced.supported_songs,
                synced.skipped_existing,
                synced.added
            ),
            (1, 1, 1, 0)
        );
        assert_eq!(synced.message, Some(NeteaseSyncMessage::AllSynced));
        assert!(api.adds().is_empty());
    }

    #[tokio::test]
    async fn liked_planning_resolves_the_target_after_validation() {
        let api = MockApi::new(true, |_| None);
        let plan = prepare_plan(&api, SyncTarget::Liked, &songs([1]))
            .await
            .plan;
        assert!(plan.compare_succeeded);
        assert_eq!(plan.pending, vec![0]);
        assert_eq!(plan.message, None);
        assert_eq!(
            api.calls(),
            vec![
                Call::Ensure,
                Call::SongDetail(vec![1]),
                Call::Liked,
                Call::PlaylistDetail(91)
            ]
        );

        let api = MockApi::new(true, |call| matches!(call, Call::Liked).then(no_liked));
        let plan = prepare_plan(&api, SyncTarget::Liked, &songs([1]))
            .await
            .plan;
        assert!(!plan.compare_succeeded);
        assert!(plan.pending.is_empty());
        assert_eq!(plan.supported_songs, 1);
        assert_eq!(plan.message, Some(NeteaseSyncMessage::CompareFailed));
    }

    #[tokio::test]
    async fn plans_keep_duplicate_counts_when_every_song_is_confirmed_unknown() {
        for target in [SyncTarget::Liked, SyncTarget::Playlist(91)] {
            let api = MockApi::new(true, |call| {
                matches!(call, Call::SongDetail(_)).then(|| json!({"code": 200, "songs": []}))
            });
            let input = vec![song(1), named(1, "duplicate"), unsupported()];
            let plan = prepare_plan(&api, target, &input).await.plan;
            assert!(!plan.compare_succeeded);
            assert_eq!(
                (
                    plan.total_songs,
                    plan.supported_songs,
                    plan.skipped_unsupported,
                    plan.skipped_existing
                ),
                (3, 0, 2, 1)
            );
            assert_eq!(plan.message, Some(NeteaseSyncMessage::NoSupportedSongs));
            assert_eq!(
                api.count(|call| matches!(call, Call::Liked | Call::PlaylistDetail(_))),
                0
            );
        }
    }

    #[tokio::test]
    async fn liked_sync_reports_empty_missing_target_and_successful_uploads() {
        let api = MockApi::new(true, |call| matches!(call, Call::Liked).then(no_liked));
        let empty = sync_songs(&api, SyncTarget::Liked, &[]).await;
        assert_eq!(empty.message, Some(NeteaseSyncMessage::EmptySongs));
        assert_eq!(empty.target_playlist_id, None);
        assert!(api.calls().is_empty());
        let missing = sync_songs(&api, SyncTarget::Liked, &songs([1])).await;
        assert_eq!(missing.total_songs, 1);
        assert_eq!((missing.added, missing.failed), (0, 0));
        assert_eq!(missing.message, Some(NeteaseSyncMessage::CompareFailed));
        assert_eq!(missing.target_playlist_id, None);

        let api = MockApi::new(true, |_| None);
        let added = sync_songs(&api, SyncTarget::Liked, &songs([1])).await;
        assert_eq!(
            (
                added.total_songs,
                added.supported_songs,
                added.added,
                added.failed
            ),
            (1, 1, 1, 0)
        );
        assert_eq!(added.target_playlist_id, Some(91));
        assert_eq!(api.count(|call| *call == Call::Liked), 1);
        assert_eq!(api.adds(), vec![(vec![1], None)]);
    }

    #[tokio::test]
    async fn liked_sync_after_logging_out_reports_login_required_without_requests() {
        // 退出登录后 uid 为空，红心歌单查询只会得到「没查清」
        let api = MockApi::new(false, |call| {
            matches!(call, Call::Liked).then(|| fail("signed out"))
        });
        let logged_out = sync_songs(&api, SyncTarget::Liked, &songs([1, 2])).await;
        assert_eq!(logged_out.message, Some(NeteaseSyncMessage::LoginRequired));
        assert_eq!((logged_out.total_songs, logged_out.supported_songs), (2, 2));
        assert_eq!((logged_out.added, logged_out.failed), (0, 0));
        assert_eq!(logged_out.target_playlist_id, None);

        let unsupported = sync_songs(&api, SyncTarget::Liked, &[unsupported()]).await;
        assert_eq!(
            unsupported.message,
            Some(NeteaseSyncMessage::NoSupportedSongs)
        );
        assert_eq!(unsupported.skipped_unsupported, 1);
        assert!(api.calls().is_empty());
    }

    #[tokio::test]
    async fn switching_accounts_mid_sync_rejects_every_later_write_without_sending_it() {
        let account = Arc::new(Mutex::new(Some("account-a".to_string())));
        let switch = account.clone();
        let api = MockApi::with_account(true, account, move |call| match call {
            Call::Add { .. } => {
                *switch.lock() = Some("account-b".into());
                Some(ok())
            }
            _ => None,
        });
        let result = sync_songs(&api, Some(91).into(), &songs(1..=100)).await;
        assert_eq!((result.added, result.failed), (50, 50));
        assert_eq!(result.rejected_song_ids, (51..=100).collect::<Vec<_>>());
        assert_eq!(result.rejection_message.as_deref(), Some("code 301"));
        assert_eq!(api.adds().len(), 1);
    }

    #[tokio::test]
    async fn every_write_is_bound_to_the_account_locked_at_sync_start() {
        let api = mixed_batch(|call| match call {
            Call::Token => Some(json!("test-check-token")),
            Call::Add { token: Some(_), .. } => Some(rejected_524()),
            _ => None,
        });
        let result = sync_songs(&api, None.into(), &songs([1, 2])).await;
        assert_eq!((result.added, result.failed), (2, 0));
        let accounts = api.write_accounts.lock().clone();
        assert!(api.count(|call| matches!(call, Call::Like(_))) > 0);
        assert_eq!(
            accounts.len(),
            api.adds().len() + api.count(|call| matches!(call, Call::Like(_)))
        );
        assert!(
            accounts.iter().all(|account| account == "account-a"),
            "{accounts:?}"
        );
    }

    #[tokio::test]
    async fn a_write_refused_because_the_account_changed_is_never_retried_as_the_new_account() {
        // 客户端发现凭据已换成别的账号时不发送、按 301 返回；会话随后核对出换号，不再预热重试
        let account = Arc::new(Mutex::new(Some("account-a".to_string())));
        let switch = account.clone();
        let api = MockApi::with_account(true, account, move |call| match call {
            Call::Add { .. } => {
                *switch.lock() = Some("account-b".into());
                Some(code(301))
            }
            _ => None,
        });
        let mut session = AddSession::new(&api, 91, Some("account-a".into()));
        assert_eq!(session.add(&[1, 2]).await, AddOutcome::account_switched());
        assert_eq!(api.adds().len(), 1);
        assert_eq!(api.count(|call| *call == Call::Ensure), 0);
    }

    #[test]
    fn local_candidates_keep_the_first_row_of_each_song_in_input_order() {
        let input = vec![song(8), unsupported(), named(8, "duplicate"), song(3)];
        let summary = local_candidates(&input);
        assert_eq!(
            summary
                .candidates
                .iter()
                .map(|candidate| (candidate.index, candidate.netease_id))
                .collect::<Vec<_>>(),
            vec![(0, 8), (3, 3)]
        );
        assert_eq!(
            (
                summary.supported,
                summary.skipped_existing,
                summary.skipped_unsupported
            ),
            (2, 1, 1)
        );
    }

    #[test]
    fn fingerprints_normalize_names_artists_and_round_durations() {
        assert_eq!(normalize_artist("B / A & A，B"), "a|b");
        assert_eq!(normalize_artist("A feat. B"), "a|b");
        assert_eq!(normalize_token(" 晴天 A-B_C! "), "晴天abc");
        assert_eq!(fingerprint("", "artist", 1), None);
        assert_eq!(fingerprint("song", "", 1), None);
        assert_eq!(
            fingerprint("Song", "Artist", 0).as_deref(),
            Some("song|artist|0")
        );
        let summary = parse_song_detail_summary(&json!({"code": 200, "songs": [
            {"id": 3, "name": " Song! ", "ar": [{"name": "B"}, {"name": "A"}], "dt": 2499},
            {"id": 3, "name": "Song", "ar": [{"name": "A"}, {"name": "B"}], "dt": 2500},
            {"id": 0, "name": "", "ar": []},
            null
        ]}))
        .unwrap();
        assert_eq!(summary.ids, HashSet::from([3]));
        assert_eq!(
            summary.fingerprints,
            HashSet::from(["song|a|b|0".to_string(), "song|a|b|1".to_string()])
        );
        assert_eq!(
            song_artist(
                &json!({"ar": [null, 3, {}, {"name": ""}, {"name": " "}, {"name": null}, {"name": " A "}, {"name": "B"}, {"name": "A"}]})
            ),
            "A / B / A"
        );
    }

    #[test]
    fn song_details_must_succeed_and_list_songs_even_when_none_match() {
        let summary = parse_song_detail_summary(&json!({"code": 200, "songs": []})).unwrap();
        assert!(summary.ids.is_empty() && summary.fingerprints.is_empty());
        for body in [
            json!({"code": 200}),
            json!({"code": 200, "songs": null}),
            json!({"code": 200, "songs": {"id": 1}}),
            code(301),
            json!("invalid"),
        ] {
            assert!(parse_song_detail_summary(&body).is_none(), "{body}");
        }
    }

    #[tokio::test]
    async fn song_details_without_a_song_list_never_mark_songs_unsupported() {
        let api = MockApi::new(true, |call| matches!(call, Call::SongDetail(_)).then(ok));
        assert_eq!(resolvable_song_ids(&api, &[1]).await, None);
        let validated = validate_candidates(&api, local_candidates(&songs([1, 2]))).await;
        assert_eq!((validated.supported, validated.skipped_unsupported), (2, 0));

        // 写入失败后的复查拿不到歌曲列表时，失败的歌仍记为失败而不是不支持
        let api = MockApi::new(true, |call| match call {
            Call::SongDetail(_) => Some(ok()),
            Call::Add { .. } => Some(code(500)),
            _ => None,
        });
        let result = sync_songs(&api, Some(91).into(), &songs([1])).await;
        assert_eq!(
            (result.added, result.failed, result.skipped_unsupported),
            (0, 1, 0)
        );
        assert_eq!(result.message, None);
    }

    #[test]
    fn liked_lookup_separates_confirmed_absence_from_failures() {
        assert_eq!(
            parse_liked_lookup(&liked(42), UID),
            LikedPlaylistLookup::Found(42)
        );
        assert_eq!(
            parse_liked_lookup(&liked(42), 8),
            LikedPlaylistLookup::Missing
        );
        assert_eq!(
            parse_liked_lookup(&no_liked(), UID),
            LikedPlaylistLookup::Missing
        );
        assert_eq!(
            parse_liked_lookup(&code(301), UID),
            LikedPlaylistLookup::SessionExpired
        );
        for body in [
            code(200),
            code(500),
            json!({"msg": "oops"}),
            json!("invalid"),
        ] {
            assert_eq!(parse_liked_lookup(&body, UID), LikedPlaylistLookup::Unknown);
        }
        let zero = json!({"code": 200, "playlist": [{"id": 0, "specialType": 5, "creator": {"userId": UID}}]});
        assert_eq!(parse_liked_lookup(&zero, UID), LikedPlaylistLookup::Missing);
    }

    #[test]
    fn track_ids_keep_remote_order_without_invalid_or_repeated_ids() {
        let body = json!({"code": 200, "playlist": {"trackIds": [{"id": 3}, {"id": 0}, {"id": 2}, {"id": 3}, {"id": -1}, null]}});
        assert_eq!(parse_playlist_track_ids(&body), Some((vec![3, 2], 2)));
        assert_eq!(parse_playlist_track_ids(&code(301)), None);
        for incomplete in [
            code(200),
            json!({"code": 200, "playlist": null}),
            json!({"code": 200, "playlist": []}),
        ] {
            assert_eq!(parse_playlist_track_ids(&incomplete), None, "{incomplete}");
        }
        assert_eq!(
            parse_playlist_track_ids(
                &json!({"code": 200, "playlist": {"trackIds": [], "trackCount": 0}})
            ),
            Some((vec![], 0))
        );
        assert_eq!(
            parse_playlist_track_ids(&json!({"code": 200, "playlist": {"trackCount": 4}})),
            Some((vec![], 4))
        );
        assert_eq!(
            parse_playlist_track_ids(
                &json!({"code": 200, "playlist": {"trackIds": [{"id": 3}], "trackCount": 0}})
            ),
            Some((vec![3], 0))
        );
        assert_eq!(
            parse_playlist_track_ids(
                &json!({"code": 200, "playlist": {"trackIds": [{"id": 3}], "trackCount": "invalid"}})
            ),
            Some((vec![3], 1))
        );
    }

    #[test]
    fn remote_playlists_keep_owned_valid_and_unique_entries() {
        let owned = |id: u64, name: &str, count: i64| NeteaseRemotePlaylist {
            id,
            name: name.into(),
            track_count: count,
        };
        let body = json!({"code": 200, "playlist": [
            {"id": 101, "name": "Daily", "trackCount": 12, "creator": {"userId": 7}},
            {"id": 102, "name": "Subscribed", "trackCount": 30, "creator": {"userId": 8}},
            {"id": 101, "name": "Duplicate", "trackCount": 99, "creator": {"userId": 7}}
        ]});
        assert_eq!(
            parse_remote_playlists(&body, Some(7)).unwrap(),
            vec![owned(101, "Daily", 12)]
        );
        let fallback = json!({"code": 200, "playlists": [{"id": 201, "name": "Fallback", "trackCount": 3, "creator": {"userId": 9}}]});
        assert_eq!(
            parse_remote_playlists(&fallback, Some(9)).unwrap(),
            vec![owned(201, "Fallback", 3)]
        );
        let items = json!({"code": 200, "playlist": [null, 3, {}, {"id": 0, "name": "invalid id"}, {"id": 8, "name": " "},
            {"id": 8, "name": " First "}, {"id": 8, "name": "Duplicate", "trackCount": 99},
            {"id": 2, "name": "Second", "trackCount": -1, "creator": {"userId": 7}}]});
        assert_eq!(
            parse_remote_playlists(&items, None).unwrap(),
            vec![owned(8, "First", 0), owned(2, "Second", -1)]
        );
        let creators = json!({"code": 200, "playlist": [{"id": 1, "name": "missing"}, {"id": 2, "name": "empty", "creator": {}}, {"id": 3, "name": "owned", "creator": {"userId": 7}}]});
        let ids = |owner| {
            parse_remote_playlists(&creators, owner)
                .unwrap()
                .into_iter()
                .map(|playlist| playlist.id)
                .collect::<Vec<_>>()
        };
        assert_eq!(ids(None), vec![1, 2, 3]);
        assert_eq!(ids(Some(0)), vec![1, 2]);
        assert_eq!(ids(Some(7)), vec![3]);
        let primary =
            json!({"code": 200, "playlist": [], "playlists": [{"id": 1, "name": "fallback"}]});
        assert!(parse_remote_playlists(&primary, None).unwrap().is_empty());
        let object =
            json!({"code": 200, "playlist": {}, "playlists": [{"id": 1, "name": "fallback"}]});
        assert_eq!(parse_remote_playlists(&object, None).unwrap().len(), 1);
    }

    #[test]
    fn remote_playlist_failures_are_errors_instead_of_an_empty_list() {
        for (body, message) in [
            (
                json!({"code": 301, "msg": "login required"}),
                "login required",
            ),
            (
                json!({"code": 500, "msg": " "}),
                "NetEase playlist request failed with code 500",
            ),
            (json!({}), "NetEase playlist request failed with code -1"),
            (
                code(200),
                "NetEase playlist response is missing the playlist list",
            ),
        ] {
            let error = parse_remote_playlists(&body, None).unwrap_err();
            assert!(error.to_string().contains(message), "{error}");
        }
        assert!(
            parse_remote_playlists(&json!({"code": 200, "playlist": []}), None)
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn signed_out_clients_cannot_list_sync_targets() {
        let client = NeteaseClient::new(&reqwest::Client::new())
            .with_cookie_jar(Arc::new(reqwest::cookie::Jar::default()));
        let error = client.sync_target_playlists(UID).await.unwrap_err();
        assert!(error.to_string().contains(SYNC_LOGIN_REQUIRED));
    }
}
