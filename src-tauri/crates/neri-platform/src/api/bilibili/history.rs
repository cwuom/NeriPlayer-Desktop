// B 站观看历史上报（对齐 Android BiliHistoryApi）
//
// 参数与 PiliPlus 的 heartBeat 一致（只带 bvid/aid、cid、type、played_time、csrf）。
// 账号在 B 站暂停了历史记录时 PiliPlus 整体停掉心跳，这里同样尊重该设置；
// 暂停状态每次发送前现查，不缓存，用户刚在 B 站暂停历史也不会再多发一条；查不清时不发。
// 每次上报只用调用方指定账号的一份凭据快照，Jar 里已经换成别的账号时不发送

use std::future::Future;
use std::sync::Arc;

use reqwest::cookie::{CookieStore, Jar};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::api::transport::{parse_json_response, FallbackHttp};
use neri_common::error::{AppError, AppResult};

const HEARTBEAT_URL: &str = "https://api.bilibili.com/x/click-interface/web/heartbeat";
const HISTORY_SHADOW_URL: &str = "https://api.bilibili.com/x/v2/history/shadow";
const HEARTBEAT_TYPE_UGC: &str = "3";
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/124.0.0.0 Safari/537.36";
const REFERER: &str = "https://www.bilibili.com";

/// 观看历史按 aid + cid 记到具体分 P 上；有 bvid 时优先用 bvid
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BiliPlayHistoryTarget {
    pub aid: Option<u64>,
    pub bvid: Option<String>,
    pub cid: u64,
}

pub fn heartbeat_form(
    target: &BiliPlayHistoryTarget,
    played_sec: i64,
    csrf: &str,
) -> AppResult<Vec<(&'static str, String)>> {
    let video = match (
        target
            .bvid
            .as_deref()
            .map(str::trim)
            .filter(|bvid| !bvid.is_empty()),
        target.aid.filter(|aid| *aid > 0),
    ) {
        (Some(bvid), _) => ("bvid", bvid.to_string()),
        (None, Some(aid)) => ("aid", aid.to_string()),
        (None, None) => return Err(AppError::Api("Bili heartbeat needs a bvid or aid".into())),
    };
    if target.cid == 0 {
        return Err(AppError::Api("Bili heartbeat needs a cid".into()));
    }
    Ok(vec![
        video,
        ("cid", target.cid.to_string()),
        ("type", HEARTBEAT_TYPE_UGC.into()),
        ("played_time", played_sec.max(-1).to_string()),
        ("csrf", csrf.to_string()),
    ])
}

/// 上报流程中的两个请求；测试按顺序注入应答，生产环境由 [`BiliHistoryApi`] 发出
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum HistoryRequest {
    Shadow,
    Heartbeat(Vec<(&'static str, String)>),
}

/// 一次上报用的登录凭据：账号摘要、csrf 和 Cookie 头出自同一次读取
struct HistoryCredentials {
    account: String,
    csrf: String,
    cookie_header: String,
}

/// 需要 SESSDATA 和 bili_jct 同时存在才算能上报的登录态；账号按 SESSDATA 的摘要区分，凭据本身不外传
fn history_credentials(jar: &Jar) -> Option<HistoryCredentials> {
    let header = jar.cookies(
        &"https://api.bilibili.com/"
            .parse()
            .expect("valid bilibili URL"),
    )?;
    let cookies = header.to_str().ok()?;
    let value = |name: &str| {
        cookies
            .split(';')
            .filter_map(|pair| pair.trim().split_once('='))
            .find(|(key, value)| *key == name && !value.trim().is_empty())
            .map(|(_, value)| value.trim().to_string())
    };
    let session = value("SESSDATA")?;
    Some(HistoryCredentials {
        account: hex::encode(Sha256::digest(session.as_bytes())),
        csrf: value("bili_jct")?,
        cookie_header: cookies.to_owned(),
    })
}

fn business_code(body: &Value) -> i64 {
    body.get("code").and_then(Value::as_i64).unwrap_or(-1)
}

/// 返回是否真的发出了心跳：未登录或账号暂停了历史记录时跳过
async fn report_heartbeat_with<F, Fut>(
    csrf: Option<String>,
    target: &BiliPlayHistoryTarget,
    played_sec: i64,
    mut execute: F,
) -> AppResult<bool>
where
    F: FnMut(HistoryRequest) -> Fut,
    Fut: Future<Output = AppResult<Value>>,
{
    let Some(csrf) = csrf else {
        return Ok(false);
    };
    let form = heartbeat_form(target, played_sec, &csrf)?;
    let shadow = execute(HistoryRequest::Shadow).await?;
    let code = business_code(&shadow);
    if code != 0 {
        return Err(AppError::Api(format!(
            "Bili history shadow failed: code={code}"
        )));
    }
    // 只有明确没暂停才上报；data 缺失或不是布尔值时不能当成允许记录
    match shadow.get("data").and_then(Value::as_bool) {
        Some(false) => {}
        Some(true) => return Ok(false),
        None => {
            return Err(AppError::Api(
                "Bili history shadow did not say whether history is paused".into(),
            ))
        }
    }
    let code = business_code(&execute(HistoryRequest::Heartbeat(form)).await?);
    if code != 0 {
        return Err(AppError::Api(format!(
            "Bili heartbeat rejected: code={code}"
        )));
    }
    Ok(true)
}

/// 观看历史接口；请求走平台通道，但 Cookie 头取自上报开始时的凭据快照，不随 Jar 中途换号
pub struct BiliHistoryApi {
    http: FallbackHttp,
    cookie_jar: Arc<Jar>,
}

impl BiliHistoryApi {
    pub fn new(http: FallbackHttp, cookie_jar: Arc<Jar>) -> Self {
        Self { http, cookie_jar }
    }

    pub fn has_login(&self) -> bool {
        history_credentials(&self.cookie_jar).is_some()
    }

    /// 当前登录账号的摘要；上报时据此确认凭据仍是开始计时的那个账号
    pub fn account(&self) -> Option<String> {
        history_credentials(&self.cookie_jar).map(|credentials| credentials.account)
    }

    /// 以 `account` 的身份上报；Jar 里已经退出或换成别的账号时不发请求、返回 false
    pub async fn report_heartbeat(
        &self,
        target: &BiliPlayHistoryTarget,
        played_sec: i64,
        account: &str,
    ) -> AppResult<bool> {
        let credentials =
            history_credentials(&self.cookie_jar).filter(|found| found.account == account);
        let cookie_header = credentials
            .as_ref()
            .map(|found| found.cookie_header.clone())
            .unwrap_or_default();
        report_heartbeat_with(
            credentials.map(|found| found.csrf),
            target,
            played_sec,
            |request| self.execute(request, &cookie_header, account),
        )
        .await
    }

    async fn execute(
        &self,
        request: HistoryRequest,
        cookie_header: &str,
        account: &str,
    ) -> AppResult<Value> {
        let response = match request {
            HistoryRequest::Shadow => {
                self.http
                    .send(|client| {
                        client
                            .get(HISTORY_SHADOW_URL)
                            .header(reqwest::header::COOKIE, cookie_header)
                            .header("User-Agent", USER_AGENT)
                            .header("Referer", REFERER)
                    })
                    .await?
            }
            // 心跳是写请求，只在连接建立失败时换代理重试；换通道前已经换号就不再补发
            HistoryRequest::Heartbeat(form) => {
                self.http
                    .send_once_if(
                        |client| {
                            client
                                .post(HEARTBEAT_URL)
                                .header(reqwest::header::COOKIE, cookie_header)
                                .header("User-Agent", USER_AGENT)
                                .header("Referer", REFERER)
                                .form(&form)
                        },
                        || self.account().as_deref() == Some(account),
                    )
                    .await?
            }
        };
        parse_json_response(response, "bilibili history").await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::VecDeque;
    use std::sync::Mutex;

    fn target() -> BiliPlayHistoryTarget {
        BiliPlayHistoryTarget {
            aid: Some(170001),
            bvid: Some("BV17x411w7KC".into()),
            cid: 279786,
        }
    }

    struct FakeHistory {
        requests: Mutex<Vec<HistoryRequest>>,
        responses: Mutex<VecDeque<AppResult<Value>>>,
    }

    impl FakeHistory {
        fn new(responses: Vec<AppResult<Value>>) -> Self {
            Self {
                requests: Mutex::default(),
                responses: Mutex::new(responses.into()),
            }
        }

        fn respond(&self, request: HistoryRequest) -> std::future::Ready<AppResult<Value>> {
            self.requests.lock().unwrap().push(request);
            std::future::ready(
                self.responses
                    .lock()
                    .unwrap()
                    .pop_front()
                    .expect("unexpected request"),
            )
        }

        async fn report(&self, csrf: Option<&str>, played_sec: i64) -> AppResult<bool> {
            report_heartbeat_with(csrf.map(str::to_string), &target(), played_sec, |request| {
                self.respond(request)
            })
            .await
        }

        fn kinds(&self) -> Vec<&'static str> {
            self.requests
                .lock()
                .unwrap()
                .iter()
                .map(|request| match request {
                    HistoryRequest::Shadow => "shadow",
                    HistoryRequest::Heartbeat(_) => "heartbeat",
                })
                .collect()
        }
    }

    #[test]
    fn heartbeat_form_follows_the_minimal_ugc_parameter_set() {
        assert_eq!(
            heartbeat_form(&target(), 42, "csrf-token").unwrap(),
            [
                ("bvid", "BV17x411w7KC".to_string()),
                ("cid", "279786".into()),
                ("type", "3".into()),
                ("played_time", "42".into()),
                ("csrf", "csrf-token".into()),
            ]
        );
    }

    #[test]
    fn heartbeat_falls_back_to_aid_and_keeps_the_completed_marker() {
        let without_bvid = BiliPlayHistoryTarget {
            bvid: Some(" ".into()),
            ..target()
        };
        let form = heartbeat_form(&without_bvid, -1, "c").unwrap();

        assert_eq!(form[0], ("aid", "170001".to_string()));
        assert!(form.iter().all(|(name, _)| *name != "bvid"));
        assert_eq!(form[3], ("played_time", "-1".to_string()));
        assert_eq!(heartbeat_form(&target(), -9, "c").unwrap()[3].1, "-1");
        let anonymous = BiliPlayHistoryTarget {
            aid: None,
            bvid: None,
            cid: 1,
        };
        assert!(heartbeat_form(&anonymous, 1, "c").is_err());
    }

    #[tokio::test]
    async fn paused_account_history_skips_the_heartbeat() {
        let history = FakeHistory::new(vec![Ok(json!({"code":0,"data":true}))]);

        assert!(!history.report(Some("csrf"), 10).await.unwrap());
        assert_eq!(history.kinds(), ["shadow"]);
    }

    #[tokio::test]
    async fn pausing_history_on_bilibili_stops_the_very_next_heartbeat() {
        let history = FakeHistory::new(vec![
            Ok(json!({"code":0,"data":false})),
            Ok(json!({"code":0})),
            Ok(json!({"code":0,"data":true})),
        ]);

        assert!(history.report(Some("csrf"), 10).await.unwrap());
        assert!(!history.report(Some("csrf"), 20).await.unwrap());
        assert_eq!(history.kinds(), ["shadow", "heartbeat", "shadow"]);
    }

    #[tokio::test]
    async fn active_history_posts_the_heartbeat_with_the_login_csrf() {
        let history = FakeHistory::new(vec![
            Ok(json!({"code":0,"data":false})),
            Ok(json!({"code":0})),
        ]);

        assert!(history.report(Some("csrf-token"), 15).await.unwrap());
        let requests = history.requests.lock().unwrap();
        let HistoryRequest::Heartbeat(form) = &requests[1] else {
            panic!("second request must be the heartbeat");
        };
        assert!(form.contains(&("played_time", "15".into())));
        assert!(form.contains(&("csrf", "csrf-token".into())));
    }

    #[tokio::test]
    async fn rejected_heartbeat_and_failed_shadow_surface_as_errors() {
        let rejected = FakeHistory::new(vec![
            Ok(json!({"code":0,"data":false})),
            Ok(json!({"code":-111})),
        ]);
        assert!(rejected
            .report(Some("csrf"), 1)
            .await
            .unwrap_err()
            .to_string()
            .contains("code=-111"));

        let shadow = FakeHistory::new(vec![Ok(json!({"code":-101}))]);
        assert!(shadow.report(Some("csrf"), 1).await.is_err());
        assert_eq!(shadow.kinds(), ["shadow"]);
    }

    #[tokio::test]
    async fn an_unknown_pause_state_never_sends_the_heartbeat() {
        for body in [
            json!({"code":0,"data":null}),
            json!({"code":0}),
            json!({"code":0,"data":"false"}),
        ] {
            let history = FakeHistory::new(vec![Ok(body.clone())]);
            assert!(history.report(Some("csrf"), 1).await.is_err(), "{body}");
            assert_eq!(history.kinds(), ["shadow"], "{body}");
        }
    }

    #[tokio::test]
    async fn missing_csrf_means_no_login_and_no_request() {
        let history = FakeHistory::new(Vec::new());

        assert!(!history.report(None, 1).await.unwrap());
        assert!(history.kinds().is_empty());
    }

    #[test]
    fn login_needs_both_sessdata_and_bili_jct() {
        let url = "https://api.bilibili.com/".parse().unwrap();
        let jar = Arc::new(Jar::default());
        let api = BiliHistoryApi::new(
            FallbackHttp::new(&reqwest::Client::new(), "test"),
            jar.clone(),
        );

        assert!(!api.has_login());
        jar.add_cookie_str("SESSDATA=session; Domain=bilibili.com; Path=/", &url);
        assert!(!api.has_login());
        jar.add_cookie_str("bili_jct=csrf-token; Domain=bilibili.com; Path=/", &url);
        assert!(api.has_login());
        let credentials = history_credentials(&jar).unwrap();
        assert_eq!(credentials.csrf, "csrf-token");
        assert!(!credentials.account.contains("session"));
        assert_eq!(api.account(), Some(credentials.account.clone()));
        jar.add_cookie_str("SESSDATA=other; Domain=bilibili.com; Path=/", &url);
        assert_ne!(api.account(), Some(credentials.account));
    }

    #[tokio::test]
    async fn signed_out_report_never_touches_the_network() {
        // 指向不可路由的代理：只要发出任何请求就会报错，而不是返回 Ok(false)
        let http = reqwest::Client::builder()
            .proxy(reqwest::Proxy::all("http://127.0.0.1:9").unwrap())
            .build()
            .unwrap();
        let api = BiliHistoryApi::new(FallbackHttp::new(&http, "test"), Arc::new(Jar::default()));

        assert!(!api
            .report_heartbeat(&target(), 10, "account")
            .await
            .unwrap());
    }

    #[tokio::test]
    async fn a_report_for_an_account_that_was_switched_away_never_touches_the_network() {
        let url = "https://api.bilibili.com/".parse().unwrap();
        let jar = Arc::new(Jar::default());
        jar.add_cookie_str("SESSDATA=session-a; Domain=bilibili.com; Path=/", &url);
        jar.add_cookie_str("bili_jct=csrf-a; Domain=bilibili.com; Path=/", &url);
        let http = reqwest::Client::builder()
            .proxy(reqwest::Proxy::all("http://127.0.0.1:9").unwrap())
            .build()
            .unwrap();
        let api = BiliHistoryApi::new(FallbackHttp::new(&http, "test"), jar.clone());
        let account_a = api.account().unwrap();
        jar.add_cookie_str("SESSDATA=session-b; Domain=bilibili.com; Path=/", &url);

        assert!(!api
            .report_heartbeat(&target(), 10, &account_a)
            .await
            .unwrap());
        // 账号还是 a 时才真的去发请求（这里指向不可达的代理，所以报错）
        let account_b = api.account().unwrap();
        assert!(api
            .report_heartbeat(&target(), 10, &account_b)
            .await
            .is_err());
    }
}
