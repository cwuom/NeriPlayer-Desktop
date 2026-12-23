use neri_model::ServerSongRef;
use url::Url;

use super::profile::{account_scope, normalized_base, ServerProfile};

const ENDPOINT: &str = "rest/getCoverArt.view";
const MARKER: &str = "neri-cover=v1:";
pub(super) const COVER_SIZE: &str = "600";
const MAX_ID: usize = 8192;

/// 服务器封面的可移植引用，与 Android `SubsonicCoverReference` 一致
///
/// 地址本身是不带认证的 `getCoverArt`，片段里的指纹说明该用哪个账号签名，换设备同步后仍能取图
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CoverReference {
    base_url: String,
    pub cover_art_id: String,
    scope: String,
}

impl CoverReference {
    pub fn create(profile: &ServerProfile, cover_art_id: &str) -> Option<String> {
        if cover_art_id.trim().is_empty() || cover_art_id.len() > MAX_ID {
            return None;
        }
        let base = normalized_base(&profile.base_url)?;
        let scope = account_scope(&base, &profile.username)?;
        let mut url = base.join(ENDPOINT).ok()?;
        url.query_pairs_mut()
            .append_pair("id", cover_art_id)
            .append_pair("size", COVER_SIZE);
        url.set_fragment(Some(&format!("{MARKER}{scope}")));
        Some(url.into())
    }

    /// 带封面标记的地址，不管是否有效；这类地址不带签名发出去只会被拒绝
    pub fn is_marked(raw: &str) -> bool {
        raw.split_once('#')
            .is_some_and(|(_, fragment)| fragment.starts_with("neri-cover"))
    }

    pub fn parse(raw: &str) -> Option<Self> {
        let mut url = Url::parse(raw).ok()?;
        if !matches!(url.scheme(), "http" | "https")
            || !url.username().is_empty()
            || url.password().is_some()
            || url.host_str() == Some(ServerSongRef::RESOURCE_HOST)
        {
            return None;
        }
        let scope = url.fragment()?.strip_prefix(MARKER)?.to_owned();
        let is_fingerprint = scope.len() == 64
            && scope
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'));
        let base_path = url.path().strip_suffix(ENDPOINT)?.to_owned();
        if !is_fingerprint || !base_path.ends_with('/') {
            return None;
        }
        let query: Vec<(String, String)> = url.query_pairs().into_owned().collect();
        let [(id_key, id), (size_key, size)] = query.as_slice() else {
            return None;
        };
        if id_key != "id" || size_key != "size" || size != COVER_SIZE {
            return None;
        }
        if id.trim().is_empty() || id.len() > MAX_ID {
            return None;
        }
        let cover_art_id = id.clone();
        url.set_path(&base_path);
        url.set_query(None);
        url.set_fragment(None);
        Some(Self {
            base_url: url.into(),
            cover_art_id,
            scope,
        })
    }

    pub fn belongs_to(&self, profile: &ServerProfile) -> bool {
        profile.base_url == self.base_url && profile.scope().as_deref() == Some(self.scope.as_str())
    }
}
