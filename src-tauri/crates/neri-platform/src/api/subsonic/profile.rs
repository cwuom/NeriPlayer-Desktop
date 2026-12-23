use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use url::{Host, Url};

use neri_model::ServerSongRef;

use super::error::{FailureKind, SubsonicResult};

/// 一台服务器上的一个账号；不含密码，可以交给前端
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerProfile {
    /// 规范写法的 UUID，写进歌曲引用；重新登录、改名都不变
    pub id: String,
    pub label: String,
    /// 规范化的基础地址，恒以 `/` 结尾
    pub base_url: String,
    pub username: String,
    #[serde(default = "enabled_by_default")]
    pub enabled: bool,
    /// 每次修改加一；请求期间变了就丢弃结果
    #[serde(default)]
    pub revision: u64,
}

fn enabled_by_default() -> bool {
    true
}

impl ServerProfile {
    pub fn draft(label: &str, address: &str, username: &str) -> SubsonicResult<Self> {
        let base = normalized_base(address).ok_or(FailureKind::InvalidInput)?;
        let username = username.trim();
        if username.is_empty() {
            return Err(FailureKind::InvalidInput.into());
        }
        Ok(Self {
            id: uuid::Uuid::new_v4().hyphenated().to_string(),
            label: label_or_host(label, &base),
            base_url: base.into(),
            username: username.to_owned(),
            enabled: true,
            revision: 0,
        })
    }

    /// 改名或换密码后的配置；地址和用户名属于歌曲身份的一部分，不能改
    pub fn revised(&self, label: &str) -> SubsonicResult<Self> {
        let base = normalized_base(&self.base_url).ok_or(FailureKind::InvalidInput)?;
        Ok(Self {
            label: label_or_host(label, &base),
            revision: self.revision + 1,
            ..self.clone()
        })
    }

    pub fn is_well_formed(&self) -> bool {
        uuid::Uuid::parse_str(&self.id).is_ok_and(|id| id.hyphenated().to_string() == self.id)
            && normalized_base(&self.base_url).is_some_and(|base| base.as_str() == self.base_url)
            && !self.username.trim().is_empty()
    }

    /// 封面地址里标记账号用的指纹；只用来在本机找回配置，不能反推出认证信息
    pub fn scope(&self) -> Option<String> {
        account_scope(&normalized_base(&self.base_url)?, &self.username)
    }

    /// 本机或局域网地址，优先直连
    pub fn is_local_network(&self) -> bool {
        Url::parse(&self.base_url).is_ok_and(|url| is_local_host(&url))
    }
}

fn label_or_host(label: &str, base: &Url) -> String {
    match label.trim() {
        "" => base.host_str().unwrap_or_default().to_owned(),
        label => label.to_owned(),
    }
}

/// 只接受不带账号、查询和片段的 http(s) 地址；端口和子路径保留，结尾统一成一个 `/`
pub(super) fn normalized_base(raw: &str) -> Option<Url> {
    let mut url = Url::parse(raw.trim()).ok()?;
    let plain = matches!(url.scheme(), "http" | "https")
        && url.username().is_empty()
        && url.password().is_none()
        && url.query().is_none()
        && url.fragment().is_none()
        && url
            .host_str()
            .is_some_and(|host| host != ServerSongRef::RESOURCE_HOST);
    if !plain {
        return None;
    }
    let path = format!("{}/", url.path().trim_end_matches('/'));
    url.set_path(&path);
    Some(url)
}

pub(super) fn account_scope(base: &Url, username: &str) -> Option<String> {
    let username = username.trim();
    if username.is_empty() {
        return None;
    }
    Some(hex::encode(Sha256::digest(
        format!("{base}\n{username}").as_bytes(),
    )))
}

fn is_local_host(url: &Url) -> bool {
    match url.host() {
        Some(Host::Ipv4(address)) => {
            address.is_loopback() || address.is_private() || address.is_link_local()
        }
        Some(Host::Ipv6(address)) => {
            let head = address.segments()[0];
            address.is_loopback() || (head & 0xfe00) == 0xfc00 || (head & 0xffc0) == 0xfe80
        }
        Some(Host::Domain(domain)) => {
            let domain = domain.trim_end_matches('.');
            // 不带点的主机名只能由局域网解析
            !domain.contains('.')
                || [".local", ".lan", ".localhost", ".home.arpa"]
                    .iter()
                    .any(|suffix| domain.ends_with(suffix))
        }
        None => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_are_normalized_like_android() {
        for (raw, expected) in [
            ("https://Music.Example.com", "https://music.example.com/"),
            (
                " https://music.example.com/navidrome ",
                "https://music.example.com/navidrome/",
            ),
            ("http://10.0.0.2:4533///", "http://10.0.0.2:4533/"),
            (
                "https://music.example.com:443/a/b//",
                "https://music.example.com/a/b/",
            ),
        ] {
            assert_eq!(normalized_base(raw).unwrap().as_str(), expected, "{raw}");
        }
        for raw in [
            "",
            "music.example.com",
            "ftp://music.example.com/",
            "https://user@music.example.com/",
            "https://user:pass@music.example.com/",
            "https://music.example.com/?u=a",
            "https://music.example.com/#x",
            "https://neri-server.invalid/",
        ] {
            assert!(normalized_base(raw).is_none(), "{raw}");
        }
    }

    #[test]
    fn drafts_fall_back_to_the_host_as_label() {
        let profile = ServerProfile::draft("  ", "https://music.example.com/x", " me ").unwrap();
        assert_eq!(profile.label, "music.example.com");
        assert_eq!(profile.username, "me");
        assert!(profile.is_well_formed());
        assert!(ServerProfile::draft("Home", "https://music.example.com", " ").is_err());

        let renamed = profile.revised("Home").unwrap();
        assert_eq!(
            (renamed.id.as_str(), renamed.revision),
            (profile.id.as_str(), 1)
        );
        assert_eq!(renamed.label, "Home");
    }

    #[test]
    fn local_hosts_are_recognised() {
        for (raw, local) in [
            ("http://127.0.0.1:4533", true),
            ("http://192.168.1.4:4533", true),
            ("http://172.20.0.4", true),
            ("http://[::1]:4533", true),
            ("http://[fd00::4]:4533", true),
            ("http://nas:4533", true),
            ("http://nas.local:4533", true),
            ("https://music.example.com", false),
            ("https://8.8.8.8", false),
        ] {
            let profile = ServerProfile::draft("", raw, "me").unwrap();
            assert_eq!(profile.is_local_network(), local, "{raw}");
        }
    }
}
