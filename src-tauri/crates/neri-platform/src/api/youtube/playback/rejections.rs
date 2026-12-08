//! googlevideo 拒绝直链（403）的记录，对齐 Android YouTubeStreamRejections
//!
//! 播放和下载共用同一份进程级记录：一边撞上的结论另一边也该看到。
//! 某首歌某个客户端的流被拒后，这首歌半小时内先问别的客户端；带 pot 的流连续被拒，
//! 说明这个会话铸出的 token 普遍不被认，半小时内所有歌都先问不需要 token 的客户端，
//! 省得每首歌都白付一次 player 请求、签名求解和尾字节探测。
//! WEB_REMIX、WEB_CREATOR、TV 挂的是同一个会话 token，哪个被拒都算数。
//! 会话等了也铸不出 token、或要 token 的客户端不带 pot 的流被拦下时，同样半小时内先问不需要 token 的客户端：
//! 每首歌都要白等铸造和探测，VISIONOS 却一次就成

use std::collections::{HashMap, VecDeque};
use std::sync::Mutex;

const GVS_REJECTION_THRESHOLD: u32 = 2;
const GVS_COOLDOWN_MS: u64 = 30 * 60 * 1000;
const TOKENLESS_FIRST_MS: u64 = 30 * 60 * 1000;
const VIDEO_REJECTION_TTL_MS: u64 = 30 * 60 * 1000;
const MAX_TRACKED_VIDEOS: usize = 128;
const MAX_TRACKED_STREAMS: usize = 128;

const CLIENTS_WITHOUT_PO_TOKEN: [&str; 2] = ["VISIONOS", "ANDROID_VR"];
const CLIENTS_REQUIRING_PO_TOKEN: [&str; 3] = ["WEB_REMIX", "WEB_CREATOR", "TVHTML5"];

#[derive(Default)]
pub(super) struct StreamRejections {
    session: Option<String>,
    /// 换会话时加一；探测发出时取一次，回来时据此丢掉换会话之前的结论
    generation: u64,
    gvs_rejections: u32,
    gvs_cooling_down_until_ms: u64,
    tokenless_first_until_ms: u64,
    /// 最近记录的排在后面，超出上限丢最前面的
    rejected_clients_by_video: VecDeque<(String, HashMap<String, u64>)>,
    /// 同一条链接会从播放和下载、多次恢复里重复报上来，只能算一次拒绝
    recorded_streams: VecDeque<String>,
}

impl StreamRejections {
    pub(super) fn generation(&self) -> u64 {
        self.generation
    }

    /// 换了账号或 Cookie，之前被拒的结论不再代表新会话
    pub(super) fn sync_session(&mut self, session: &str) {
        if self.session.as_deref() == Some(session) {
            return;
        }
        if self.session.is_some() {
            self.reset();
        }
        self.session = Some(session.to_owned());
    }

    fn reset(&mut self) {
        self.generation = self.generation.wrapping_add(1);
        self.gvs_rejections = 0;
        self.gvs_cooling_down_until_ms = 0;
        self.tokenless_first_until_ms = 0;
        self.rejected_clients_by_video.clear();
        self.recorded_streams.clear();
    }

    /// 返回这条链接之前没记过且结论没有过时
    pub(super) fn record(
        &mut self,
        video_id: &str,
        client_name: &str,
        had_po_token: bool,
        stream_url: &str,
        now_ms: u64,
        expected_generation: Option<u64>,
    ) -> bool {
        if self.is_stale(expected_generation)
            || self.recorded_streams.iter().any(|url| url == stream_url)
        {
            return false;
        }
        self.recorded_streams.push_back(stream_url.to_owned());
        while self.recorded_streams.len() > MAX_TRACKED_STREAMS {
            self.recorded_streams.pop_front();
        }
        if !client_name.is_empty() {
            let mut clients = self
                .rejected_clients_by_video
                .iter()
                .position(|(video, _)| video == video_id)
                .and_then(|index| self.rejected_clients_by_video.remove(index))
                .map(|(_, clients)| clients)
                .unwrap_or_default();
            clients.insert(
                client_name.to_owned(),
                now_ms.saturating_add(VIDEO_REJECTION_TTL_MS),
            );
            self.rejected_clients_by_video
                .push_back((video_id.to_owned(), clients));
            while self.rejected_clients_by_video.len() > MAX_TRACKED_VIDEOS {
                self.rejected_clients_by_video.pop_front();
            }
        }
        // 探测可能在冷却到期后才回 403，先清掉到期的计数，否则这一次会直接续上半小时
        self.refresh_gvs_cooldown(now_ms);
        if had_po_token && CLIENTS_REQUIRING_PO_TOKEN.contains(&client_name) {
            self.gvs_rejections += 1;
            if self.gvs_rejections >= GVS_REJECTION_THRESHOLD {
                self.gvs_cooling_down_until_ms = now_ms.saturating_add(GVS_COOLDOWN_MS);
            }
        }
        // 令牌铸不出时会交出 TV、WEB_CREATOR 不带 pot 的直链，被拦下说明眼下离不开令牌
        if !had_po_token && CLIENTS_REQUIRING_PO_TOKEN.contains(&client_name) {
            self.tokenless_first_until_ms = now_ms.saturating_add(TOKENLESS_FIRST_MS);
        }
        true
    }

    /// 会话肯等也没铸出 GVS token：要 token 的客户端仍留在后面兜底只有登录才能放的内容
    pub(super) fn record_gvs_token_unavailable(
        &mut self,
        now_ms: u64,
        expected_generation: Option<u64>,
    ) {
        if !self.is_stale(expected_generation) {
            self.tokenless_first_until_ms = now_ms.saturating_add(TOKENLESS_FIRST_MS);
        }
    }

    /// 宿主后台预热的结论只记给发起预热的会话；还没解析过任何歌时它就是当前会话
    pub(super) fn record_gvs_token_unavailable_for(&mut self, session: &str, now_ms: u64) {
        if self
            .session
            .as_deref()
            .is_some_and(|current| current != session)
        {
            return;
        }
        self.sync_session(session);
        self.record_gvs_token_unavailable(now_ms, None);
    }

    /// token 通过了尾字节校验，连续被拒的计数从头算
    pub(super) fn record_gvs_accepted(&mut self, now_ms: u64, expected_generation: Option<u64>) {
        if !self.is_stale(expected_generation) && !self.refresh_gvs_cooldown(now_ms) {
            self.gvs_rejections = 0;
        }
    }

    /// 这首歌解析时该往后放的客户端
    pub(super) fn deprioritized_clients(&mut self, video_id: &str, now_ms: u64) -> Vec<String> {
        let mut rejected = Vec::new();
        if let Some(index) = self
            .rejected_clients_by_video
            .iter()
            .position(|(video, _)| video == video_id)
        {
            let clients = &mut self.rejected_clients_by_video[index].1;
            clients.retain(|_, expires_at| *expires_at > now_ms);
            rejected.extend(clients.keys().cloned());
            if clients.is_empty() {
                self.rejected_clients_by_video.remove(index);
            }
        }
        if self.refresh_gvs_cooldown(now_ms) || now_ms < self.tokenless_first_until_ms {
            for client in CLIENTS_REQUIRING_PO_TOKEN {
                if !rejected.iter().any(|name| name == client) {
                    rejected.push(client.to_owned());
                }
            }
        }
        rejected
    }

    pub(super) fn is_gvs_cooling_down(&mut self, now_ms: u64) -> bool {
        self.refresh_gvs_cooldown(now_ms)
    }

    fn is_stale(&self, expected_generation: Option<u64>) -> bool {
        expected_generation.is_some_and(|generation| generation != self.generation)
    }

    fn refresh_gvs_cooldown(&mut self, now_ms: u64) -> bool {
        if self.gvs_cooling_down_until_ms == 0 {
            return false;
        }
        if now_ms < self.gvs_cooling_down_until_ms {
            return true;
        }
        // 冷却结束重新计数，否则之后单独一次拒绝就会立刻再冷却半小时
        self.gvs_cooling_down_until_ms = 0;
        self.gvs_rejections = 0;
        false
    }
}

/// 解析开始时绑定的拒绝记录：探测、铸造的结论回来时会话已经换了就丢弃，不能写进新会话
#[derive(Clone, Copy)]
pub(super) struct SessionRecords<'a> {
    pub(super) rejections: &'a Mutex<StreamRejections>,
    pub(super) generation: Option<u64>,
}

#[cfg(test)]
impl<'a> SessionRecords<'a> {
    /// 取当前会话的代次；正式解析在同步会话的同一次加锁里取，见 `sync_playback_session`
    pub(super) fn current(rejections: &'a Mutex<StreamRejections>) -> Self {
        Self {
            rejections,
            generation: rejections.lock().ok().map(|records| records.generation()),
        }
    }
}

/// 不需要 GVS token 的客户端提到最前，被拒过的挪到最后。
/// 被拒的仍留在末尾兜底：只有它能放的内容（会员专享等）不能因此彻底放不了
pub(super) fn reorder_after_rejection<T>(
    profiles: Vec<T>,
    client_name: impl Fn(&T) -> &str,
    deprioritized: &[String],
) -> Vec<T> {
    if deprioritized.is_empty() {
        return profiles;
    }
    let (rejected, rest): (Vec<_>, Vec<_>) = profiles.into_iter().partition(|profile| {
        deprioritized
            .iter()
            .any(|name| name == client_name(profile))
    });
    let (mut ordered, others): (Vec<_>, Vec<_>) = rest
        .into_iter()
        .partition(|profile| CLIENTS_WITHOUT_PO_TOKEN.contains(&client_name(profile)));
    ordered.extend(others);
    ordered.extend(rejected);
    ordered
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_700_000_000_000;
    const MINUTE: u64 = 60_000;

    fn stream(index: usize) -> String {
        format!("https://rr1---sn.googlevideo.com/videoplayback?id=stream-{index}")
    }

    fn reject(
        rejections: &mut StreamRejections,
        video_id: &str,
        client: &str,
        had_po_token: bool,
        index: usize,
        at: u64,
    ) -> bool {
        rejections.record(video_id, client, had_po_token, &stream(index), at, None)
    }

    fn sorted(mut clients: Vec<String>) -> Vec<String> {
        clients.sort();
        clients
    }

    #[test]
    fn a_rejected_client_is_pushed_back_only_for_that_video_until_it_expires() {
        let mut rejections = StreamRejections::default();
        reject(&mut rejections, "video-a", "VISIONOS", false, 1, NOW);
        assert_eq!(
            rejections.deprioritized_clients("video-a", NOW),
            ["VISIONOS"]
        );
        assert!(rejections.deprioritized_clients("video-b", NOW).is_empty());
        reject(&mut rejections, "video-c", "WEB_REMIX", true, 2, NOW);
        assert!(rejections
            .deprioritized_clients("video-c", NOW + 31 * MINUTE)
            .is_empty());
    }

    #[test]
    fn two_tokenized_rejections_push_every_token_client_back_for_every_video() {
        let mut rejections = StreamRejections::default();
        reject(&mut rejections, "video-a", "WEB_REMIX", true, 3, NOW);
        assert!(!rejections.is_gvs_cooling_down(NOW));
        reject(&mut rejections, "video-b", "WEB_REMIX", true, 4, NOW);
        assert!(rejections.is_gvs_cooling_down(NOW));
        assert_eq!(
            sorted(rejections.deprioritized_clients("video-c", NOW)),
            ["TVHTML5", "WEB_CREATOR", "WEB_REMIX"]
        );
        // 冷却结束后重新计数，单独一次拒绝不会立刻再冷却
        assert!(!rejections.is_gvs_cooling_down(NOW + 31 * MINUTE));
        reject(
            &mut rejections,
            "video-d",
            "WEB_REMIX",
            true,
            5,
            NOW + 32 * MINUTE,
        );
        assert!(!rejections.is_gvs_cooling_down(NOW + 32 * MINUTE));
    }

    #[test]
    fn a_rejection_that_lands_after_the_cooldown_expired_starts_a_fresh_count() {
        let mut rejections = StreamRejections::default();
        reject(&mut rejections, "video-a", "WEB_REMIX", true, 13, NOW);
        reject(&mut rejections, "video-b", "WEB_REMIX", true, 14, NOW);
        // 探测在冷却到期前发出、到期后才回 403，中间没人查过冷却状态
        reject(
            &mut rejections,
            "video-c",
            "WEB_REMIX",
            true,
            15,
            NOW + 31 * MINUTE,
        );
        assert!(!rejections.is_gvs_cooling_down(NOW + 31 * MINUTE));
    }

    #[test]
    fn a_probe_answered_after_a_session_change_leaves_the_new_session_alone() {
        let mut rejections = StreamRejections::default();
        rejections.sync_session("account-a");
        let old_session = rejections.generation();
        rejections.sync_session("account-a");
        assert_eq!(rejections.generation(), old_session);
        rejections.sync_session("account-b");
        assert!(!rejections.record(
            "video-a",
            "WEB_REMIX",
            true,
            &stream(16),
            NOW,
            Some(old_session)
        ));
        assert!(rejections.deprioritized_clients("video-a", NOW).is_empty());
        // 新会话自己的 403 照常记录
        let current = rejections.generation();
        assert!(rejections.record(
            "video-a",
            "WEB_REMIX",
            true,
            &stream(17),
            NOW,
            Some(current)
        ));
        assert_eq!(
            rejections.deprioritized_clients("video-a", NOW),
            ["WEB_REMIX"]
        );
    }

    #[test]
    fn an_accepted_probe_from_a_previous_session_does_not_reset_the_new_count() {
        let mut rejections = StreamRejections::default();
        rejections.sync_session("account-a");
        let old_session = rejections.generation();
        rejections.sync_session("account-b");
        reject(&mut rejections, "video-a", "WEB_REMIX", true, 18, NOW);
        rejections.record_gvs_accepted(NOW, Some(old_session));
        reject(&mut rejections, "video-b", "WEB_REMIX", true, 19, NOW);
        assert!(rejections.is_gvs_cooling_down(NOW));
    }

    #[test]
    fn an_accepted_token_in_between_keeps_web_remix_in_front() {
        let mut rejections = StreamRejections::default();
        reject(&mut rejections, "video-a", "WEB_REMIX", true, 6, NOW);
        rejections.record_gvs_accepted(NOW, None);
        reject(&mut rejections, "video-b", "WEB_REMIX", true, 7, NOW);
        assert!(!rejections.is_gvs_cooling_down(NOW));
    }

    #[test]
    fn rejections_without_a_token_or_from_tokenless_clients_do_not_start_a_cooldown() {
        let mut rejections = StreamRejections::default();
        reject(&mut rejections, "video-a", "WEB_REMIX", false, 8, NOW);
        reject(&mut rejections, "video-b", "WEB_CREATOR", false, 9, NOW);
        reject(&mut rejections, "video-c", "VISIONOS", true, 10, NOW);
        reject(&mut rejections, "video-d", "ANDROID_VR", true, 11, NOW);
        assert!(!rejections.is_gvs_cooling_down(NOW));
    }

    #[test]
    fn a_stream_rejected_for_lacking_a_token_sends_every_video_to_tokenless_clients_first() {
        let mut rejections = StreamRejections::default();
        reject(&mut rejections, "video-a", "WEB_CREATOR", false, 30, NOW);
        let logged_in_order = vec![
            "WEB_REMIX",
            "TVHTML5",
            "WEB_CREATOR",
            "VISIONOS",
            "ANDROID_VR",
        ];
        assert_eq!(
            reorder_after_rejection(
                logged_in_order,
                |name| name,
                &rejections.deprioritized_clients("video-b", NOW)
            ),
            [
                "VISIONOS",
                "ANDROID_VR",
                "WEB_REMIX",
                "TVHTML5",
                "WEB_CREATOR"
            ]
        );
        // 和带 token 被拒的冷却分开计：不影响冷却计数，半小时后恢复登录态顺序
        assert!(!rejections.is_gvs_cooling_down(NOW));
        assert!(rejections
            .deprioritized_clients("video-b", NOW + 31 * MINUTE)
            .is_empty());
    }

    #[test]
    fn a_tokenless_client_rejection_does_not_reorder_other_videos() {
        let mut rejections = StreamRejections::default();
        reject(&mut rejections, "video-a", "VISIONOS", false, 31, NOW);
        assert!(rejections.deprioritized_clients("video-b", NOW).is_empty());
    }

    #[test]
    fn a_token_the_session_could_not_mint_sends_later_songs_to_tokenless_clients_first() {
        let mut rejections = StreamRejections::default();
        rejections.sync_session("account-a");
        let old_session = rejections.generation();
        rejections.sync_session("account-b");
        rejections.record_gvs_token_unavailable(NOW, Some(old_session));
        assert!(
            rejections.deprioritized_clients("video-a", NOW).is_empty(),
            "换会话前的结论不能带进新会话"
        );
        let current = rejections.generation();
        rejections.record_gvs_token_unavailable(NOW, Some(current));
        assert_eq!(
            sorted(rejections.deprioritized_clients("video-a", NOW)),
            ["TVHTML5", "WEB_CREATOR", "WEB_REMIX"]
        );
        // 和带 token 被拒的冷却分开计，半小时后恢复原顺序
        assert!(!rejections.is_gvs_cooling_down(NOW));
        assert!(rejections
            .deprioritized_clients("video-a", NOW + 31 * MINUTE)
            .is_empty());
        rejections.record_gvs_token_unavailable(NOW, None);
        rejections.sync_session("account-c");
        assert!(rejections.deprioritized_clients("video-a", NOW).is_empty());
    }

    #[test]
    fn a_background_warm_result_only_counts_for_its_own_session() {
        let mut rejections = StreamRejections::default();
        // 启动预热时还没解析过任何歌
        rejections.record_gvs_token_unavailable_for("account-a", NOW);
        assert_eq!(rejections.deprioritized_clients("video-a", NOW).len(), 3);
        rejections.sync_session("account-b");
        rejections.record_gvs_token_unavailable_for("account-a", NOW);
        assert!(rejections.deprioritized_clients("video-a", NOW).is_empty());
        rejections.record_gvs_token_unavailable_for("account-b", NOW);
        assert_eq!(rejections.deprioritized_clients("video-a", NOW).len(), 3);
    }

    #[test]
    fn a_rejected_web_creator_token_counts_toward_the_same_cooldown() {
        let mut rejections = StreamRejections::default();
        reject(&mut rejections, "video-a", "WEB_CREATOR", true, 20, NOW);
        reject(&mut rejections, "video-b", "WEB_REMIX", true, 21, NOW);
        assert!(rejections.is_gvs_cooling_down(NOW));
    }

    #[test]
    fn the_same_rejected_stream_reported_twice_counts_once() {
        let mut rejections = StreamRejections::default();
        assert!(reject(
            &mut rejections,
            "video-a",
            "WEB_REMIX",
            true,
            100,
            NOW
        ));
        assert!(!reject(
            &mut rejections,
            "video-a",
            "WEB_REMIX",
            true,
            100,
            NOW
        ));
        assert!(!rejections.is_gvs_cooling_down(NOW));
    }

    #[test]
    fn a_stream_without_a_known_client_records_nothing_per_video() {
        let mut rejections = StreamRejections::default();
        reject(&mut rejections, "video-a", "", false, 12, NOW);
        assert!(rejections.deprioritized_clients("video-a", NOW).is_empty());
    }

    #[test]
    fn tracked_videos_and_streams_stay_bounded() {
        let mut rejections = StreamRejections::default();
        for index in 0..=MAX_TRACKED_VIDEOS {
            reject(
                &mut rejections,
                &format!("video-{index}"),
                "VISIONOS",
                false,
                index,
                NOW,
            );
        }
        assert_eq!(
            rejections.rejected_clients_by_video.len(),
            MAX_TRACKED_VIDEOS
        );
        assert_eq!(rejections.recorded_streams.len(), MAX_TRACKED_STREAMS);
        assert!(rejections.deprioritized_clients("video-0", NOW).is_empty());
        assert_eq!(
            rejections.deprioritized_clients(&format!("video-{MAX_TRACKED_VIDEOS}"), NOW),
            ["VISIONOS"]
        );
        // 被挤出去的旧链接再次上报时重新计数
        assert!(reject(
            &mut rejections,
            "video-0",
            "VISIONOS",
            false,
            0,
            NOW
        ));
    }

    #[test]
    fn reordering_puts_tokenless_clients_first_and_rejected_ones_last() {
        let logged_in_order = vec![
            "WEB_REMIX",
            "TVHTML5",
            "WEB_CREATOR",
            "TVHTML5",
            "VISIONOS",
            "ANDROID_VR",
        ];
        assert_eq!(
            reorder_after_rejection(logged_in_order.clone(), |name| name, &["WEB_REMIX".into()]),
            [
                "VISIONOS",
                "ANDROID_VR",
                "TVHTML5",
                "WEB_CREATOR",
                "TVHTML5",
                "WEB_REMIX"
            ]
        );
        // 没有被拒的记录时保持原顺序，包括用户手动选的来源
        assert_eq!(
            reorder_after_rejection(logged_in_order.clone(), |name| name, &[]),
            logged_in_order
        );
    }
}
