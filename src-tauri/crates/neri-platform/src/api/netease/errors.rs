// 网易云业务码分类与海外出口搜索结果解密（对齐 Android NeteaseApiErrors）
use std::fmt;

use serde_json::Value;

use super::crypto;
use neri_common::error::{AppError, AppResult};

// 官方客户端 u42.a.B1() 按风控处理的业务码：网关按出口 IP 信誉拦截，验证页只能在官方客户端完成
const RISK_CONTROL_CODES: [i64; 9] = [-462, -461, -460, -449, -448, -447, -446, -445, -444];
const THROTTLED_CODES: [i64; 5] = [405, 406, 408, 415, 416];
const SUCCESS_CODE: i64 = 200;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NeteaseFailureKind {
    /// 出口 IP 被风控，应用内解除不了，只能换网络
    RiskControl,
    /// 官方客户端交给验证码或限流处理，短时间内重试只会延长限制
    Throttled,
    Other,
}

impl NeteaseFailureKind {
    /// 风控和限流再发请求也拿不到结果，调用方不能自动回退或重试
    pub fn blocks_retry(self) -> bool {
        matches!(self, Self::RiskControl | Self::Throttled)
    }

    fn tag(self) -> &'static str {
        match self {
            Self::RiskControl => "NETEASE_RISK_CONTROL",
            Self::Throttled => "NETEASE_THROTTLED",
            Self::Other => "NETEASE_API",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NeteaseApiFailure {
    pub code: i64,
    pub kind: NeteaseFailureKind,
    pub message: Option<String>,
}

/// 前端按 `NETEASE_<分类> code=<业务码>` 识别失败原因（src/modules/search/neteaseFailure.ts），两边格式要一起改
impl fmt::Display for NeteaseApiFailure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} code={}", self.kind.tag(), self.code)?;
        match &self.message {
            Some(message) => write!(f, ": {message}"),
            None => Ok(()),
        }
    }
}

impl From<NeteaseApiFailure> for AppError {
    fn from(failure: NeteaseApiFailure) -> Self {
        AppError::Api(failure.to_string())
    }
}

pub fn is_netease_risk_control_code(code: i64) -> bool {
    RISK_CONTROL_CODES.contains(&code)
}

fn business_code(body: &Value) -> Option<i64> {
    body.get("code").and_then(|value| {
        value
            .as_i64()
            .or_else(|| value.as_str().and_then(|text| text.trim().parse().ok()))
    })
}

/// 缺少 code 字段时按成功处理，由调用方按结果结构判断
pub fn netease_api_failure(body: &Value) -> Option<NeteaseApiFailure> {
    let code = business_code(body)?;
    if code == SUCCESS_CODE {
        return None;
    }
    let message = non_blank(&body["message"])
        .or_else(|| non_blank(&body["msg"]))
        .or_else(|| non_blank(&body["data"]["blockText"]));
    let kind = if is_netease_risk_control_code(code) {
        NeteaseFailureKind::RiskControl
    } else if THROTTLED_CODES.contains(&code) {
        NeteaseFailureKind::Throttled
    } else {
        NeteaseFailureKind::Other
    };
    Some(NeteaseApiFailure {
        code,
        kind,
        message,
    })
}

/// 必须明确返回 code=200 的接口：缺 code 也算失败，业务码按风控、限流分类
pub(super) fn require_success(body: &Value, context: &str) -> AppResult<()> {
    if let Some(failure) = netease_api_failure(body) {
        return Err(failure.into());
    }
    match business_code(body) {
        Some(SUCCESS_CODE) => Ok(()),
        _ => Err(AppError::Api(format!("{context} response has no code"))),
    }
}

pub(super) fn non_blank(value: &Value) -> Option<String> {
    let text = value.as_str()?.trim();
    (!text.is_empty()).then(|| text.to_string())
}

/// 海外出口的搜索结果是加密字符串，解开后替换回 result，其他响应原样返回；
/// 风控、限流时 result 可能仍是密文，先交给调用方按业务码报错，不当成坏数据
pub fn decode_abroad_search_body(mut body: Value) -> AppResult<Value> {
    if netease_api_failure(&body).is_some() {
        return Ok(body);
    }
    let Some(encrypted) = body.get("result").and_then(Value::as_str) else {
        return Ok(body);
    };
    let abroad = match &body["abroad"] {
        Value::Bool(flag) => *flag,
        Value::String(flag) => flag.eq_ignore_ascii_case("true"),
        _ => false,
    };
    if !abroad && !looks_like_hex_payload(encrypted) {
        return Ok(body);
    }
    let plain = crypto::abroad_decrypt_search_result(encrypted)?;
    let result = serde_json::from_str::<Value>(&plain)
        .ok()
        .filter(Value::is_object)
        .ok_or_else(|| {
            AppError::Crypto("NetEase abroad search result is not a JSON object".into())
        })?;
    body["result"] = result;
    Ok(body)
}

fn looks_like_hex_payload(text: &str) -> bool {
    text.len() >= 128
        && text.len().is_multiple_of(128)
        && text.bytes().all(|byte| byte.is_ascii_hexdigit())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::netease::crypto::abroad_tests::ABROAD_CIPHER;
    use serde_json::json;

    fn risk_body(verify_url: &str) -> Value {
        json!({"code":-462,"data":{"blockText":"验证成功后，可进行下一步操作哦~\t","url":verify_url}})
    }

    #[test]
    fn risk_control_falls_back_to_the_block_text() {
        let failure = netease_api_failure(&risk_body(
            "https://st.music.163.com/encrypt-pages?verifyId=1",
        ))
        .unwrap();
        assert_eq!(failure.kind, NeteaseFailureKind::RiskControl);
        assert_eq!(failure.code, -462);
        assert_eq!(
            failure.message.as_deref(),
            Some("验证成功后，可进行下一步操作哦~")
        );
        // 验证页地址带 verifyId，不能进错误串和日志
        assert!(!failure.to_string().contains("verifyId"));
    }

    #[test]
    fn classifies_throttling_and_other_business_codes() {
        let throttled = netease_api_failure(&json!({"code":405,"message":"操作频繁"})).unwrap();
        assert_eq!(throttled.kind, NeteaseFailureKind::Throttled);
        assert_eq!(throttled.message.as_deref(), Some("操作频繁"));
        for code in [406, 408, 415, 416] {
            assert_eq!(
                netease_api_failure(&json!({ "code": code })).unwrap().kind,
                NeteaseFailureKind::Throttled
            );
        }
        let generic = netease_api_failure(&json!({"code":50000005})).unwrap();
        assert_eq!(generic.kind, NeteaseFailureKind::Other);
        assert_eq!(generic.code, 50000005);
        assert_eq!(generic.message, None);
        let message_order = netease_api_failure(
            &json!({"code":"500","message":"  ","msg":"from msg","data":{"blockText":"from block"}}),
        )
        .unwrap();
        assert_eq!(message_order.code, 500);
        assert_eq!(message_order.message.as_deref(), Some("from msg"));
    }

    #[test]
    fn risk_control_codes_are_recognised_without_a_response_body() {
        for code in [-462, -461, -460, -449, -448, -447, -446, -445, -444] {
            assert!(is_netease_risk_control_code(code), "{code}");
        }
        for code in [-443, -450, 405, 200] {
            assert!(!is_netease_risk_control_code(code), "{code}");
        }
    }

    #[test]
    fn success_and_responses_without_a_code_are_not_failures() {
        assert_eq!(netease_api_failure(&json!({"code":200,"result":{}})), None);
        assert_eq!(netease_api_failure(&json!({"code":"200"})), None);
        assert_eq!(netease_api_failure(&json!({"result":{"songs":[]}})), None);
    }

    #[test]
    fn required_success_also_rejects_a_missing_or_unreadable_code() {
        assert!(require_success(&json!({"code":"200"}), "test").is_ok());
        let throttled = require_success(&json!({"code":405}), "test").unwrap_err();
        assert!(throttled.to_string().contains("NETEASE_THROTTLED code=405"));
        for body in [json!({}), json!({"code":"busy"}), json!({"code":null})] {
            assert_eq!(
                require_success(&body, "test").unwrap_err().to_string(),
                "API error: test response has no code"
            );
        }
    }

    #[test]
    fn error_strings_keep_the_prefix_the_frontend_parses() {
        let cases = [
            (
                json!({"code":-460}),
                "API error: NETEASE_RISK_CONTROL code=-460",
            ),
            (
                json!({"code":405,"msg":"操作频繁"}),
                "API error: NETEASE_THROTTLED code=405: 操作频繁",
            ),
            (
                json!({"code":50000005}),
                "API error: NETEASE_API code=50000005",
            ),
        ];
        for (body, expected) in cases {
            let error: AppError = netease_api_failure(&body).unwrap().into();
            assert_eq!(error.to_string(), expected);
        }
    }

    #[test]
    fn abroad_search_results_are_decrypted_in_place() {
        let decoded =
            decode_abroad_search_body(json!({"result":ABROAD_CIPHER,"code":200,"abroad":true}))
                .unwrap();
        assert_eq!(decoded["code"], 200);
        assert_eq!(decoded["result"]["songs"][0]["name"], "晴天");
        assert_eq!(decoded["result"]["songCount"], 1);
    }

    #[test]
    fn hex_results_are_decrypted_even_when_the_abroad_flag_is_missing() {
        let decoded =
            decode_abroad_search_body(json!({"result":ABROAD_CIPHER,"code":200})).unwrap();
        assert_eq!(decoded["result"]["songCount"], 1);
    }

    #[test]
    fn ordinary_responses_pass_through_untouched() {
        for body in [
            json!({"code":200,"result":{"songs":[]}}),
            json!({"code":200,"result":"not encrypted"}),
            // 没有 abroad 标记、又不够一个分组的十六进制串不解密，交给回退链
            json!({"code":200,"result":"35b174dd82395f39a1c0"}),
            json!({"code":-462,"data":{}}),
            json!("<html>gateway</html>"),
        ] {
            assert_eq!(decode_abroad_search_body(body.clone()).unwrap(), body);
        }
    }

    #[test]
    fn risk_control_is_reported_before_any_abroad_payload_is_decrypted() {
        let body =
            json!({"code":-462,"abroad":true,"result":"abcd","data":{"blockText":"blocked"}});
        assert_eq!(decode_abroad_search_body(body.clone()).unwrap(), body);
        assert_eq!(
            netease_api_failure(&body).unwrap().kind,
            NeteaseFailureKind::RiskControl
        );
    }

    #[test]
    fn broken_abroad_payload_surfaces_as_an_error_instead_of_an_empty_result() {
        assert!(
            decode_abroad_search_body(json!({"code":200,"abroad":true,"result":"abcd"})).is_err()
        );
        assert!(
            decode_abroad_search_body(json!({"code":200,"abroad":"true","result":"abcd"})).is_err()
        );
    }
}
