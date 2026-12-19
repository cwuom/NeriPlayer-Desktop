use std::collections::HashSet;
use std::sync::{Mutex, MutexGuard, OnceLock};

use serde::{Deserialize, Serialize};

use neri_common::error::{AppError, AppResult};

const PREFIX: &str = "SYNC_PROTOCOL_UPGRADE_REQUIRED:";
const CURRENT: u8 = 4;
const EXPANDED: u8 = 5;
static APPROVALS: OnceLock<Mutex<HashSet<SyncProtocolUpgrade>>> = OnceLock::new();

#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SyncProtocolUpgrade {
    pub backend: String,
    pub target: String,
    pub fingerprint: String,
    pub source_protocol: u8,
    pub target_protocol: u8,
}

impl SyncProtocolUpgrade {
    /// 旧格式迁移到 V4，许可绑定当时的远端内容
    pub fn new(backend: &str, target: String, content: &[u8], source_protocol: u8) -> Self {
        Self {
            backend: backend.into(),
            target,
            fingerprint: super::digest(content),
            source_protocol,
            target_protocol: CURRENT,
        }
    }

    /// 曲库放不进 V4 时改用 V5。许可对整个目标有效，不绑定远端内容：确认的是每台设备都能读 V5，
    /// 期间其它设备照常同步不该让它作废
    pub fn expanded(backend: &str, target: String, source_protocol: u8) -> Self {
        Self {
            backend: backend.into(),
            fingerprint: super::digest(target.as_bytes()),
            target,
            source_protocol,
            target_protocol: EXPANDED,
        }
    }

    /// 这份远端内容可能需要的升级确认；已经是 V5 时没有
    pub fn candidates(
        backend: &str,
        target: &str,
        content: &[u8],
        source_protocol: u8,
    ) -> Vec<Self> {
        let mut result = Vec::new();
        if source_protocol < CURRENT {
            result.push(Self::new(backend, target.into(), content, source_protocol));
        }
        if source_protocol < EXPANDED {
            result.push(Self::expanded(backend, target.into(), source_protocol));
        }
        result
    }

    fn validate(&self) -> AppResult<()> {
        let supported = match self.target_protocol {
            CURRENT => matches!(self.source_protocol, 0 | 3),
            EXPANDED => {
                matches!(self.source_protocol, 0 | 3 | 4)
                    && self.fingerprint == super::digest(self.target.as_bytes())
            }
            _ => false,
        };
        if !supported
            || !matches!(self.backend.as_str(), "github" | "webdav")
            || self.target.is_empty()
            || self.target.len() > 4096
            || !super::valid_hash(&self.fingerprint)
        {
            return Err(AppError::Other(
                "Invalid sync protocol upgrade challenge".into(),
            ));
        }
        Ok(())
    }

    fn satisfied_by(&self, approved: &Self) -> bool {
        // 已经确认每台设备都能读 V5，同一目标更低的要求也就满足了
        approved == self
            || (approved.target_protocol == EXPANDED
                && approved.backend == self.backend
                && approved.target == self.target)
    }
}

fn approvals() -> AppResult<MutexGuard<'static, HashSet<SyncProtocolUpgrade>>> {
    APPROVALS
        .get_or_init(|| Mutex::new(HashSet::new()))
        .lock()
        .map_err(|_| AppError::Other("Sync protocol approval lock poisoned".into()))
}

/// 用户是否已经确认过这次升级
pub fn granted(challenge: &SyncProtocolUpgrade) -> AppResult<bool> {
    challenge.validate()?;
    Ok(approvals()?
        .iter()
        .any(|approved| challenge.satisfied_by(approved)))
}

pub fn require(challenge: &SyncProtocolUpgrade) -> AppResult<()> {
    if granted(challenge)? {
        return Ok(());
    }
    Err(AppError::Other(format!(
        "{PREFIX}{}",
        serde_json::to_string(challenge)?
    )))
}

// 每次同步都重读远端，再匹配内存许可，地址或内容变化不会继承旧许可
pub fn approve_verified(
    requested: &SyncProtocolUpgrade,
    current: &SyncProtocolUpgrade,
) -> AppResult<()> {
    requested.validate()?;
    if requested != current {
        return Err(AppError::Other(
            "Sync target or content changed; refresh the upgrade confirmation".into(),
        ));
    }
    approvals()?.insert(requested.clone());
    Ok(())
}

/// 发布成功后清掉这个目标的全部许可；只是读到远端不算用掉
pub fn consume(backend: &str, target: &str) -> AppResult<()> {
    approvals()?.retain(|approved| approved.backend != backend || approved.target != target);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn approval_is_bound_to_content_target_provider_and_versions() {
        let challenge =
            SyncProtocolUpgrade::new("github", uuid::Uuid::new_v4().to_string(), b"old", 3);
        assert!(require(&challenge).is_err());
        approve_verified(&challenge, &challenge).unwrap();
        require(&challenge).unwrap();
        let mut changed = challenge.clone();
        changed.fingerprint = super::super::digest(b"new");
        assert!(require(&changed).is_err());
        assert!(approve_verified(&challenge, &changed).is_err());
        changed = challenge.clone();
        changed.target.push_str("/other");
        assert!(require(&changed).is_err());
        changed = challenge.clone();
        changed.backend = "webdav".into();
        assert!(require(&changed).is_err());
        changed = challenge.clone();
        changed.source_protocol = 0;
        assert!(require(&changed).is_err());
        changed = challenge.clone();
        changed.target_protocol = 5;
        assert!(require(&changed).is_err());
        consume("webdav", &challenge.target).unwrap();
        require(&challenge).unwrap();
        consume("github", &challenge.target).unwrap();
        assert!(require(&challenge).is_err());
    }

    #[test]
    fn approval_for_v5_covers_the_whole_target_until_a_publication() {
        let target = uuid::Uuid::new_v4().to_string();
        let expanded = SyncProtocolUpgrade::expanded("webdav", target.clone(), 3);
        let error = require(&expanded).unwrap_err().to_string();
        assert!(error.contains("\"targetProtocol\":5"), "{error}");
        let migration = SyncProtocolUpgrade::new("webdav", target.clone(), b"old", 3);
        approve_verified(&migration, &migration).unwrap();
        assert!(
            require(&expanded).is_err(),
            "confirming V4 says nothing about V5 readers"
        );

        approve_verified(&expanded, &expanded).unwrap();
        // 远端内容变了，或者期间被其它设备升级到 V4，确认仍然有效
        for (content, source) in [(b"new".as_slice(), 0), (b"newer", 3), (b"v4", 4)] {
            for challenge in SyncProtocolUpgrade::candidates("webdav", &target, content, source) {
                require(&challenge).unwrap();
            }
        }
        let mut other = SyncProtocolUpgrade::expanded("github", target.clone(), 4);
        assert!(require(&other).is_err());
        other = SyncProtocolUpgrade::expanded("webdav", format!("{target}/other"), 4);
        assert!(require(&other).is_err());

        consume("webdav", &target).unwrap();
        assert!(require(&expanded).is_err());
        assert!(require(&migration).is_err());
    }

    #[test]
    fn upgrade_candidates_follow_the_remote_protocol() {
        let targets = |source| {
            SyncProtocolUpgrade::candidates("github", "owner/repo", b"content", source)
                .iter()
                .map(|challenge| challenge.target_protocol)
                .collect::<Vec<_>>()
        };
        assert_eq!(targets(0), [4, 5]);
        assert_eq!(targets(3), [4, 5]);
        assert_eq!(targets(4), [5]);
        assert!(targets(5).is_empty());
        let mut forged = SyncProtocolUpgrade::expanded("github", "owner/repo".into(), 4);
        forged.fingerprint = super::super::digest(b"content");
        assert!(approve_verified(&forged, &forged).is_err());
    }
}
