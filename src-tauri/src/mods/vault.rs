use neri_common::security;
use neri_mod::{CallError, Vault};

/// 模组音源的登录信息，和应用自己的登录信息一样加密存放，一个模组一份
pub(super) struct SecretVault;

fn key(mod_id: &str) -> String {
    format!("mod-session-{mod_id}")
}

impl Vault for SecretVault {
    fn read(&self, mod_id: &str) -> Result<Option<String>, CallError> {
        Ok(security::get_secret(&key(mod_id))?)
    }

    fn write(&self, mod_id: &str, value: Option<&str>) -> Result<(), CallError> {
        let written = match value {
            Some(value) => security::set_secret(&key(mod_id), value),
            None => security::delete_secret(&key(mod_id)),
        };
        if written {
            Ok(())
        } else {
            Err("the session could not be saved".into())
        }
    }
}
