//! 模组音源的登录。
//!
//! 登录后换来的会话加密存放，每个模组只碰得到自己的那一份。续期由脚本自己做，
//! 但只能替换用户已经登录的那个账号：退出或换过账号以后，还没做完的续期一律作废

use std::collections::BTreeMap;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use serde_json::{json, Map, Value};
use url::Url;

use super::{now_ms, Mods};
use crate::manifest::Permission;
use crate::net::NetworkScope;
use crate::runtime::json::{json, null, read};
use crate::runtime::{CallError, Json};
use crate::store::{InstalledMod, ModAccountCard};

const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(20);
const LOGOUT_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_NAME_CHARS: usize = 80;
const MAX_DETAIL_CHARS: usize = 80;
const MAX_BADGE_CHARS: usize = 16;
const MAX_HINT_CHARS: usize = 200;
const MAX_QR_BYTES: usize = 1_000;
const MAX_SESSION_CHARS: usize = 64 * 1024;
const MAX_URL_CHARS: usize = 2_048;
const MAX_TIME: f64 = 32_503_680_000_000.0;

/// 加密存放登录信息的地方，一个模组一份
pub trait Vault: Send + Sync {
    fn read(&self, mod_id: &str) -> Result<Option<String>, CallError>;
    /// 空着表示删掉
    fn write(&self, mod_id: &str, value: Option<&str>) -> Result<(), CallError>;
}

/// 一张等着被扫的二维码。`ticket` 是模组自己的凭据，查有没有扫过时原样交回去
#[derive(Debug, Serialize)]
pub struct QrCode {
    pub text: String,
    pub hint: String,
    pub ticket: Json,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum QrState {
    Waiting,
    Scanned,
    Expired,
    Done,
}

fn words(fields: &Map<String, Value>, name: &str, limit: usize) -> Option<String> {
    let text = match fields.get(name)? {
        Value::String(text) => text.split_whitespace().collect::<Vec<_>>().join(" "),
        Value::Number(number) => number.to_string(),
        _ => return None,
    };
    let text: String = text.chars().take(limit).collect();
    (!text.is_empty()).then_some(text)
}

/// 会话原样存着，其余的才需要读
#[derive(Deserialize)]
struct Account {
    #[serde(default)]
    session: Option<Json>,
    #[serde(default)]
    at: Option<i64>,
    #[serde(flatten)]
    fields: Map<String, Value>,
}

impl Mods {
    /// `server_hosts` 是登录表单里的服务器地址，用户亲手填写即视为允许该模组访问。
    /// 登录成了才换掉原来的，没成时原来登录着的那个账号照常能用
    pub async fn login(
        &self,
        mod_id: &str,
        values: &BTreeMap<String, String>,
        server_hosts: Vec<String>,
    ) -> Result<String, CallError> {
        let _turn = self.sign_ins.lock().await;
        let hosts = server_hosts.clone();
        self.registry
            .change(mod_id, |known| known.signing_in_hosts = hosts);
        let input = json(&json!({ "values": values }));
        let result = match self.sign_in_call(mod_id, "source.login", &input).await {
            Ok(answer) => self.sign_in(mod_id, &answer, Some(server_hosts)).await,
            Err(error) => Err(error),
        };
        self.registry
            .change(mod_id, |known| known.signing_in_hosts.clear());
        result
    }

    pub async fn start_qr(&self, mod_id: &str) -> Result<QrCode, CallError> {
        #[derive(Deserialize)]
        struct Answer {
            text: String,
            #[serde(default)]
            hint: Option<String>,
            #[serde(default)]
            ticket: Option<Json>,
        }
        let answer = self
            .sign_in_call(mod_id, "source.login.qr", &null())
            .await?;
        let answer: Answer = read(&answer)
            .ok()
            .filter(|answer: &Answer| (1..=MAX_QR_BYTES).contains(&answer.text.len()))
            .ok_or_else(|| CallError::new("login returned no code"))?;
        let hint = answer.hint.unwrap_or_default();
        Ok(QrCode {
            text: answer.text,
            hint: hint.chars().take(MAX_HINT_CHARS).collect(),
            ticket: answer.ticket.unwrap_or_else(null),
        })
    }

    pub async fn check_qr(&self, mod_id: &str, ticket: &RawValue) -> Result<QrState, CallError> {
        let answer = self
            .sign_in_call(mod_id, "source.login.check", ticket)
            .await?;
        Ok(match answer.get() {
            "\"scanned\"" => QrState::Scanned,
            "\"expired\"" => QrState::Expired,
            text if text.starts_with('{') => {
                self.sign_in(mod_id, &answer, None).await?;
                QrState::Done
            }
            _ => QrState::Waiting,
        })
    }

    /// 用户在网页上登录好了，`cookies` 只有这个模组允许访问的网站的
    pub async fn finish_web(
        &self,
        mod_id: &str,
        cookies: &BTreeMap<String, String>,
        url: &str,
        user_agent: &str,
    ) -> Result<String, CallError> {
        let input = json(&json!({ "cookies": cookies, "url": url, "userAgent": user_agent }));
        let answer = self
            .sign_in_call(mod_id, "source.login.web", &input)
            .await?;
        self.sign_in(mod_id, &answer, None).await
    }

    pub async fn logout(&self, mod_id: &str) -> Result<(), CallError> {
        let told = self
            .call(mod_id, "source.logout", &null(), LOGOUT_TIMEOUT, false)
            .await;
        if let Err(error) = told {
            // 对方的服务器没响应不该拦着用户在这台设备上退出
            self.logs.append(mod_id, 'e', &error.message);
        }
        let _turn = self.account_writes.lock().await;
        self.write_session(mod_id, None).await?;
        self.registry.change(mod_id, |known| {
            known.account_name = None;
            known.account_expired = false;
            known.account_card = ModAccountCard::default();
            known.server_hosts.clear();
        });
        Ok(())
    }

    /// 这个网址模组能不能访问
    pub fn allows_url(&self, mod_id: &str, url: &str) -> bool {
        let installed = self.registry.find(mod_id);
        installed.is_some_and(|installed| allows(&installed, url))
    }

    async fn sign_in_call(
        &self,
        mod_id: &str,
        method: &str,
        input: &RawValue,
    ) -> Result<Json, CallError> {
        self.call(mod_id, method, input, SIGN_IN_TIMEOUT, true)
            .await
    }

    /// `server_hosts` 为空表示不换服务器
    async fn sign_in(
        &self,
        mod_id: &str,
        answer: &Json,
        server_hosts: Option<Vec<String>>,
    ) -> Result<String, CallError> {
        let account: Option<Account> = read(answer).ok();
        let name = account
            .as_ref()
            .and_then(|account| words(&account.fields, "name", MAX_NAME_CHARS));
        let (Some(account), Some(name)) = (account, name) else {
            return Err("login returned no account".into());
        };
        let _turn = self.account_writes.lock().await;
        let installed = self.installed(mod_id)?;
        let card = self.draw(&installed, ModAccountCard::default(), &account.fields);
        self.write_session(mod_id, Some(account.session.unwrap_or_else(null)))
            .await?;
        let shown = name.clone();
        self.registry.change(mod_id, |known| {
            let at = now_ms().max(known.account_at + 1);
            known.account_name = Some(shown);
            known.account_at = at;
            known.signed_in_at = at;
            known.account_expired = false;
            known.account_card = card;
            if let Some(hosts) = server_hosts {
                known.server_hosts = hosts;
            }
        });
        Ok(name)
    }

    async fn write_session(&self, mod_id: &str, session: Option<Json>) -> Result<(), CallError> {
        if session
            .as_ref()
            .is_some_and(|session| session.get().len() > MAX_SESSION_CHARS)
        {
            return Err("the session is too large".into());
        }
        let id = mod_id.to_owned();
        self.offload(move |mods| {
            mods.vault
                .write(&id, session.as_ref().map(|session| session.get()))
        })
        .await
    }

    /// 只换写了的几项，写成 null 就是去掉。头像由应用去下载，所以只能来自模组获准联网的主机
    fn draw(
        &self,
        installed: &InstalledMod,
        mut card: ModAccountCard,
        fields: &Map<String, Value>,
    ) -> ModAccountCard {
        if let Some(avatar) = fields.get("avatarUrl") {
            let url = avatar.as_str();
            card.avatar_url = url.filter(|url| allows(installed, url)).map(str::to_owned);
            if url.is_some() && card.avatar_url.is_none() {
                let message = "avatarUrl is not used, its host is not in @permission network";
                self.logs.append(installed.id(), 'w', message);
            }
        }
        if fields.contains_key("detail") {
            card.detail = words(fields, "detail", MAX_DETAIL_CHARS);
        }
        if fields.contains_key("badge") {
            card.badge = words(fields, "badge", MAX_BADGE_CHARS);
        }
        if let Some(expires) = fields.get("expiresAt") {
            let at = expires.as_f64().filter(|at| *at > 0.0 && *at < MAX_TIME);
            card.expires_at = at.map(|at| at as i64);
        }
        card
    }

    /// 脚本对账号做的几件事。`at` 是它看到的时刻，对不上就是用户已经换了账号
    pub(super) async fn account_operation(
        &self,
        installed: &InstalledMod,
        operation: &str,
        input: &Json,
    ) -> Result<Json, CallError> {
        let id = installed.id();
        match operation {
            "account.state" => return Ok(state(installed)),
            "account.session" => {
                // 没有登录着的账号时，存着什么都不交出去
                if installed.account_name.is_none() {
                    return Ok(null());
                }
                let owned = id.to_owned();
                let stored = self.offload(move |mods| mods.vault.read(&owned)).await?;
                let session = stored.and_then(|text| RawValue::from_string(text).ok());
                return Ok(session.unwrap_or_else(null));
            }
            _ => {}
        }
        let account: Account = read(input)?;
        let _turn = self.account_writes.lock().await;
        let current = self
            .registry
            .find(id)
            .filter(|known| known.account_name.is_some() && known.is_granted(Permission::Account))
            .ok_or_else(|| CallError::new("nobody is signed in"))?;
        if account.at != Some(current.account_at) {
            return Err("the account has changed".into());
        }
        if operation == "account.expire" {
            self.registry
                .change(id, |known| known.account_expired = true);
            return Ok(null());
        }
        let card = self.draw(&current, current.account_card.clone(), &account.fields);
        if operation == "account.update" {
            self.registry.change(id, |known| known.account_card = card);
            return Ok(null());
        }
        let session = account
            .session
            .ok_or_else(|| CallError::new("missing argument: session"))?;
        self.write_session(id, Some(session)).await?;
        let name = words(&account.fields, "name", MAX_NAME_CHARS).or(current.account_name);
        let at = now_ms().max(current.account_at + 1);
        self.registry.change(id, |known| {
            known.account_name = name;
            known.account_at = at;
            known.account_expired = false;
            known.account_card = card;
        });
        Ok(json(&at))
    }
}

fn allows(installed: &InstalledMod, url: &str) -> bool {
    let parsed = Url::parse(url)
        .ok()
        .filter(|parsed| url.len() <= MAX_URL_CHARS && matches!(parsed.scheme(), "http" | "https"));
    parsed.is_some_and(|parsed| NetworkScope::of(installed).require(&parsed).is_ok())
}

fn state(installed: &InstalledMod) -> Json {
    let Some(name) = &installed.account_name else {
        return null();
    };
    let card = &installed.account_card;
    json(&json!({
        "name": name,
        "at": installed.account_at,
        "expired": installed.account_expired,
        "avatarUrl": card.avatar_url,
        "detail": card.detail,
        "badge": card.badge,
        "expiresAt": card.expires_at,
    }))
}
