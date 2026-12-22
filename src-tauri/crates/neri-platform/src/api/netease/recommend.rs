//! 网易云推荐：私人漫游与历史日推（对齐 Android `NeteaseRecommendApi`）。
//!
//! 只负责请求参数与业务码；漫游何时补歌、日推页怎么展示都在前端。

use serde_json::{json, Value};

use super::client::NeteaseClient;
use super::errors::{require_success, NeteaseApiFailure, NeteaseFailureKind};
use neri_common::error::{AppError, AppResult};

/// 单次请求的歌曲数；服务端可能给得更少，未登录时实测每次只回 1 首
const ROAMING_BATCH_SIZE: u32 = 3;
const ROAMING_EAPI_PATH: &str = "/eapi/v1/radio/get";
const HISTORY_DATES_PATH: &str = "/weapi/discovery/recommend/songs/history/recent";
const HISTORY_SONGS_PATH: &str = "/weapi/discovery/recommend/songs/history/detail";
const ROAMING_MODE_MAX_LEN: usize = 32;
const CODE_REQUIRES_LOGIN: i64 = 301;

/// 模式名来自前端的模式表，这里只挡住不像服务端枚举的取值
fn is_roaming_mode(value: &str) -> bool {
    (1..=ROAMING_MODE_MAX_LEN).contains(&value.len())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_uppercase() || byte == b'_')
}

fn roaming_params(mode: &str, sub_mode: Option<&str>) -> AppResult<Value> {
    if !is_roaming_mode(mode) || sub_mode.is_some_and(|value| !is_roaming_mode(value)) {
        return Err(AppError::Api("Unknown NetEase roaming mode".into()));
    }
    let mut params = json!({"mode": mode, "limit": ROAMING_BATCH_SIZE.to_string()});
    if let Some(sub_mode) = sub_mode {
        params["subMode"] = Value::from(sub_mode);
    }
    Ok(params)
}

/// 历史日推的日期只有 `yyyy-MM-dd` 一种写法
fn is_history_date(date: &str) -> bool {
    date.len() == 10
        && date.bytes().enumerate().all(|(index, byte)| match index {
            4 | 7 => byte == b'-',
            _ => byte.is_ascii_digit(),
        })
}

impl NeteaseClient {
    /// 私人漫游：按模式取下一批歌。服务端按账号记录进度，每调用一次就往后推进一批。
    /// 与经典私人 FM 是同一个接口，带模式的请求走 eapi。
    /// 未登录时接口也会回歌，但与账号无关，所以不发请求，按登录失效报错
    pub async fn get_roaming_songs(&self, mode: &str, sub_mode: Option<&str>) -> AppResult<Value> {
        let params = roaming_params(mode, sub_mode)?;
        if !self.has_login() {
            return Err(NeteaseApiFailure {
                code: CODE_REQUIRES_LOGIN,
                kind: NeteaseFailureKind::Other,
                message: None,
            }
            .into());
        }
        let body = self
            .eapi_read(ROAMING_EAPI_PATH, &params, "netease eapi roaming")
            .await?;
        require_success(&body, "NetEase roaming")?;
        Ok(body)
    }

    /// 历史日推可选的日期。黑胶会员功能，非会员的业务码照常返回，由前端当作「没有历史」
    pub async fn get_daily_history_dates(&self) -> AppResult<Value> {
        self.weapi_post(
            &format!("{}{HISTORY_DATES_PATH}", super::client::BASE_URL),
            &json!({}),
        )
        .await
    }

    /// 某一天的历史日推，日期必须来自 `get_daily_history_dates`
    pub async fn get_daily_history_songs(&self, date: &str) -> AppResult<Value> {
        if !is_history_date(date) {
            return Err(AppError::Api("Invalid NetEase daily recommend date".into()));
        }
        let body = self
            .weapi_post(
                &format!("{}{HISTORY_SONGS_PATH}", super::client::BASE_URL),
                &json!({ "date": date }),
            )
            .await?;
        require_success(&body, "NetEase daily history")?;
        Ok(body)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roaming_requests_carry_the_mode_and_batch_size() {
        assert_eq!(
            roaming_params("DEFAULT", None).unwrap(),
            json!({"mode": "DEFAULT", "limit": "3"})
        );
        assert_eq!(
            roaming_params("SCENE_RCMD", Some("NIGHT_EMO")).unwrap(),
            json!({"mode": "SCENE_RCMD", "subMode": "NIGHT_EMO", "limit": "3"})
        );
    }

    #[test]
    fn roaming_rejects_values_that_are_not_server_enums() {
        for mode in ["", "default", "A B", "模式", "A".repeat(33).as_str()] {
            assert!(roaming_params(mode, None).is_err(), "{mode}");
            assert!(roaming_params("SCENE_RCMD", Some(mode)).is_err(), "{mode}");
        }
    }

    #[test]
    fn history_dates_must_be_plain_iso_dates() {
        assert!(is_history_date("2026-12-15"));
        for date in [
            "",
            "2026-1-5",
            "2026/12/15",
            "2026-12-15 ",
            "20261215--",
            "２026-12-15",
        ] {
            assert!(!is_history_date(date), "{date}");
        }
    }

    #[tokio::test]
    async fn invalid_history_dates_fail_before_any_request() {
        let client = NeteaseClient::new(&reqwest::Client::new());
        assert!(client.get_daily_history_songs("yesterday").await.is_err());
        assert!(client.get_roaming_songs("no such", None).await.is_err());
    }

    #[tokio::test]
    async fn roaming_without_a_login_fails_before_any_request() {
        let client = NeteaseClient::new(&reqwest::Client::new());
        let error = client.get_roaming_songs("DEFAULT", None).await.unwrap_err();
        assert_eq!(error.to_string(), "API error: NETEASE_API code=301");
    }
}
