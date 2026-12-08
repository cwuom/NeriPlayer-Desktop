//! QQ 音乐歌词载荷解码，对齐 Android QQMusicLyricCodec

use base64::{engine::general_purpose::STANDARD, Engine};
use regex::Regex;
use serde_json::{Map, Value};
use std::sync::OnceLock;

fn lrc_timestamp() -> &'static Regex {
    static PATTERN: OnceLock<Regex> = OnceLock::new();
    PATTERN.get_or_init(|| Regex::new(r"\[\d{1,3}:\d{2}(?:[.:]\d{1,3})?\]").expect("lrc timestamp"))
}

/// GetPlayLyricInfo 的 req 信封：业务码非 0 返回 Err(业务码原文)，没有信封或没有歌词按“没有歌词”处理
pub(super) fn lyrics_from_play_lyric_info(
    root: &Map<String, Value>,
) -> Result<(Option<String>, Option<String>), String> {
    let Some(envelope) = root.get("req").and_then(Value::as_object) else {
        return Ok((None, None));
    };
    match envelope.get("code") {
        None | Some(Value::Null) => {}
        Some(code) if code.as_i64() == Some(0) => {}
        Some(code) => return Err(code.to_string()),
    }
    let data = envelope.get("data").and_then(Value::as_object);
    let field = |name: &str| data.and_then(|data| data.get(name)).and_then(Value::as_str);
    Ok((
        decode_qq_lyric_payload(field("lyric")),
        normalize_untranslated_placeholders(decode_qq_lyric_payload(field("trans"))),
    ))
}

/// 带 LRC 时间戳的原文直接用，否则按 base64 解码；解出来也必须带时间戳，其余内容都不当歌词
pub(super) fn decode_qq_lyric_payload(raw: Option<&str>) -> Option<String> {
    let sanitized = raw?.trim();
    if sanitized.is_empty() {
        return None;
    }
    let plain = html_unescape(sanitized);
    if lrc_timestamp().is_match(&plain) {
        return Some(plain);
    }
    let decoded = html_unescape(&decode_qq_base64_lyric(&plain)?);
    lrc_timestamp().is_match(&decoded).then_some(decoded)
}

/// 响应里的 base64 可能按行折断，先去掉空白再校验
pub(super) fn decode_qq_base64_lyric(value: &str) -> Option<String> {
    let compact: String = value.chars().filter(|c| !c.is_whitespace()).collect();
    if compact.is_empty()
        || !compact.len().is_multiple_of(4)
        || !compact
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'='))
    {
        return None;
    }
    let decoded = STANDARD.decode(compact.as_bytes()).ok()?;
    let text = String::from_utf8_lossy(&decoded).into_owned();
    lrc_timestamp().is_match(&text).then_some(text)
}

/// QQ 用一行 // 表示这句没有翻译；统一成「[时间]//」保留这个空槽，
/// 翻译按行对齐时才不会错位，显示层会忽略占位文本
pub(super) fn normalize_untranslated_placeholders(lyric: Option<String>) -> Option<String> {
    let source = lyric.filter(|value| !value.trim().is_empty())?;
    let normalized = source
        .lines()
        .map(|line| match line.find(']') {
            Some(index) if is_untranslated_placeholder(&line[index + 1..]) => {
                format!("{}//", &line[..=index])
            }
            _ => line.to_owned(),
        })
        .collect::<Vec<_>>()
        .join("\n");
    (!normalized.trim().is_empty()).then_some(normalized)
}

fn is_untranslated_placeholder(text: &str) -> bool {
    let normalized: Vec<char> = text
        .chars()
        .map(|c| if c == '／' { '/' } else { c })
        .filter(|c| !c.is_whitespace())
        .collect();
    normalized.len() >= 2 && normalized.iter().all(|c| *c == '/')
}

fn html_unescape(value: &str) -> String {
    value
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&quot;", "\"")
        .replace("&amp;", "&")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root(raw: &str) -> Map<String, Value> {
        serde_json::from_str(raw).unwrap()
    }

    #[test]
    fn play_lyric_info_envelope_decodes_lyric_and_translation() {
        let decoded = lyrics_from_play_lyric_info(&root(
            r#"{"req":{"code":0,"data":{"lyric":"WzAwOjAxLjAwXWhlbGxv","trans":"[00:01.00]你好","songID":247294300}}}"#,
        ));

        assert_eq!(
            decoded,
            Ok((
                Some("[00:01.00]hello".to_owned()),
                Some("[00:01.00]你好".to_owned())
            ))
        );
    }

    #[test]
    fn play_lyric_info_without_lyrics_or_envelope_is_empty() {
        for raw in [
            r#"{}"#,
            r#"{"req":null}"#,
            r#"{"req":{"code":0}}"#,
            r#"{"req":{"data":{"lyric":null,"trans":null}}}"#,
            r#"{"req":{"code":0,"data":{"retcode":0,"code":0,"subcode":0}}}"#,
        ] {
            assert_eq!(
                lyrics_from_play_lyric_info(&root(raw)),
                Ok((None, None)),
                "{raw}"
            );
        }
    }

    #[test]
    fn play_lyric_info_rejections_report_the_business_code() {
        assert_eq!(
            lyrics_from_play_lyric_info(&root(r#"{"req":{"code":-1}}"#)),
            Err("-1".to_owned())
        );
        assert_eq!(
            lyrics_from_play_lyric_info(&root(
                r#"{"req":{"code":"denied","data":{"lyric":"[00:01.00]x"}}}"#
            )),
            Err("\"denied\"".to_owned())
        );
    }

    #[test]
    fn placeholder_lines_are_kept_as_empty_slots_for_alignment() {
        let normalized = normalize_untranslated_placeholders(Some(
            "[ti:夜に駆ける]\n[00:00.00]／／\n[00:01.80]像是沉溺溶化一般\n[00:09.20]//\n[00:12.00] / / \n[00:31.58]你只留下了一句「再见了」"
                .to_owned(),
        ));

        assert_eq!(
            normalized.as_deref(),
            Some("[ti:夜に駆ける]\n[00:00.00]//\n[00:01.80]像是沉溺溶化一般\n[00:09.20]//\n[00:12.00]//\n[00:31.58]你只留下了一句「再见了」")
        );
    }

    #[test]
    fn translations_that_merely_contain_slashes_are_untouched() {
        assert_eq!(
            normalize_untranslated_placeholders(Some("[00:01.00]AC//DC 现场".to_owned()))
                .as_deref(),
            Some("[00:01.00]AC//DC 现场")
        );
        assert_eq!(
            normalize_untranslated_placeholders(Some("[00:00.00]//\n[00:01.00]//".to_owned()))
                .as_deref(),
            Some("[00:00.00]//\n[00:01.00]//")
        );
        assert_eq!(normalize_untranslated_placeholders(None), None);
        assert_eq!(
            normalize_untranslated_placeholders(Some("   ".to_owned())),
            None
        );
    }

    #[test]
    fn payloads_without_timestamps_are_not_lyrics() {
        assert_eq!(decode_qq_lyric_payload(Some("not-a-lyric")), None);
        assert_eq!(decode_qq_lyric_payload(Some("aGVsbG8=")), None);
        assert_eq!(decode_qq_lyric_payload(Some("aGVsbG8gd29ybGQ=")), None);
        assert_eq!(
            decode_qq_lyric_payload(Some("WzAwOjAxLjAwXWhlbGxv")).as_deref(),
            Some("[00:01.00]hello")
        );
    }

    #[test]
    fn base64_lyrics_decode_as_utf8_even_when_wrapped_across_lines() {
        assert_eq!(
            decode_qq_base64_lyric("WzAwOjAy\nLjAwXeS9 oOWlvQ==").as_deref(),
            Some("[00:02.00]你好")
        );
        assert_eq!(
            decode_qq_lyric_payload(Some("WzAwOjAy\r\nLjAwXeS9oOWlvQ==")).as_deref(),
            Some("[00:02.00]你好")
        );
    }

    #[test]
    fn base64_lyrics_must_be_well_formed_and_contain_timestamps() {
        for value in [" \n ", "abc", "ab-d", "a=bc", "cGxhaW4gd29yZHMgb25seQ=="] {
            assert_eq!(decode_qq_base64_lyric(value), None, "{value:?}");
        }
    }

    #[test]
    fn lyric_payloads_unescape_html_entities_in_plain_or_base64_form() {
        assert_eq!(decode_qq_lyric_payload(None), None);
        assert_eq!(decode_qq_lyric_payload(Some("   ")), None);
        assert_eq!(
            decode_qq_lyric_payload(Some(" [00:01.00]Tom &amp; Jerry&#39;s &quot;song&quot; "))
                .as_deref(),
            Some("[00:01.00]Tom & Jerry's \"song\"")
        );
        assert_eq!(
            decode_qq_lyric_payload(Some("WzAwOjAxLjAwXVJvY2sgJmFtcDsgUm9sbA==")).as_deref(),
            Some("[00:01.00]Rock & Roll")
        );
    }
}
