use std::collections::HashSet;
use std::sync::{Mutex, MutexGuard, OnceLock};

use serde::{Deserialize, Serialize};

use neri_common::error::{AppError, AppResult};

const PREFIX: &str = "SYNC_PROTOCOL_UPGRADE_REQUIRED:";
/// 发布时写的协议，更低的都要先确认
const CURRENT: u8 = 5;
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
    /// 远端还是旧协议时，升级前要求确认每台设备都已更新。许可绑定当时的远端内容：
    /// 确认之后内容又变了，说明仍有旧版设备在写，要重新确认
    pub fn new(backend: &str, target: String, content: &[u8], source_protocol: u8) -> Self {
        Self {
            backend: backend.into(),
            target,
            fingerprint: super::digest(content),
            source_protocol,
            target_protocol: CURRENT,
        }
    }

    fn validate(&self) -> AppResult<()> {
        if self.target_protocol != CURRENT
            || !matches!(self.source_protocol, 0 | 3 | 4)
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
}

fn approvals() -> AppResult<MutexGuard<'static, HashSet<SyncProtocolUpgrade>>> {
    APPROVALS
        .get_or_init(|| Mutex::new(HashSet::new()))
        .lock()
        .map_err(|_| AppError::Other("Sync protocol approval lock poisoned".into()))
}

pub fn require(challenge: &SyncProtocolUpgrade) -> AppResult<()> {
    challenge.validate()?;
    if approvals()?.contains(challenge) {
        return Ok(());
    }
    // 读到了别的内容，之前的许可就此作废，内容再变回去也要重新确认
    consume(&challenge.backend, &challenge.target)?;
    Err(required(challenge)?)
}

fn required(challenge: &SyncProtocolUpgrade) -> AppResult<AppError> {
    Ok(AppError::Other(format!(
        "{PREFIX}{}",
        serde_json::to_string(challenge)?
    )))
}

/// `current` 是确认时重新读到的远端状态。内容变了就带着新的状态再问一次；
/// 已经不需要升级时不留许可，由接下来的同步按实际内容处理
pub fn approve_verified(
    requested: &SyncProtocolUpgrade,
    current: Option<&SyncProtocolUpgrade>,
) -> AppResult<()> {
    requested.validate()?;
    consume(&requested.backend, &requested.target)?;
    let Some(current) = current else {
        return Ok(());
    };
    if requested != current {
        return Err(required(current)?);
    }
    approvals()?.insert(requested.clone());
    Ok(())
}

/// 清掉这个目标的全部许可：发布成功，或者远端已经不是旧协议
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
        approve_verified(&challenge, Some(&challenge)).unwrap();
        require(&challenge).unwrap();
        let mut changed = challenge.clone();
        changed.fingerprint = super::super::digest(b"new");
        assert!(require(&changed).is_err());
        assert!(
            require(&challenge).is_err(),
            "content that changed back still needs a new confirmation"
        );
        approve_verified(&challenge, Some(&challenge)).unwrap();
        let error = approve_verified(&challenge, Some(&changed))
            .unwrap_err()
            .to_string();
        assert!(error.starts_with(PREFIX), "{error}");
        assert!(error.contains(&changed.fingerprint), "{error}");
        assert!(require(&challenge).is_err());
        approve_verified(&challenge, None).unwrap();
        assert!(
            require(&challenge).is_err(),
            "a remote that needs no upgrade leaves no approval behind"
        );
        approve_verified(&challenge, Some(&challenge)).unwrap();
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
        changed.target_protocol = 4;
        assert!(require(&changed).is_err());
        approve_verified(&challenge, Some(&challenge)).unwrap();
        consume("webdav", &challenge.target).unwrap();
        require(&challenge).unwrap();
        consume("github", &challenge.target).unwrap();
        assert!(require(&challenge).is_err());
    }

    #[test]
    fn every_older_protocol_needs_a_confirmation_to_move_to_v5() {
        let target = uuid::Uuid::new_v4().to_string();
        for source in [0, 3, 4] {
            let challenge = SyncProtocolUpgrade::new("webdav", target.clone(), b"old", source);
            let error = require(&challenge).unwrap_err().to_string();
            assert!(error.starts_with(PREFIX), "{error}");
            assert!(error.contains("\"targetProtocol\":5"), "{error}");
        }
        let current = SyncProtocolUpgrade::new("webdav", target, b"current", 5);
        assert!(approve_verified(&current, Some(&current)).is_err());
    }
}
