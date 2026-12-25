use std::io::Read;

use encoding_rs::{Encoding, UTF_8};

use crate::runtime::CallError;

/// 表单各项都是文字。返回 Content-Type 和内容
pub(super) fn form(parts: &[(String, String)]) -> (String, Vec<u8>) {
    let boundary = format!("----neri{:032x}", rand::random::<u128>());
    let mut body = String::new();
    for (name, value) in parts {
        // 名字里的引号和换行会让对方读错项
        let name = name
            .replace('"', "%22")
            .replace('\r', "%0D")
            .replace('\n', "%0A");
        body.push_str(&format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"{name}\"\r\n\r\n{value}\r\n"
        ));
    }
    body.push_str(&format!("--{boundary}--\r\n"));
    (
        format!("multipart/form-data; boundary={boundary}"),
        body.into_bytes(),
    )
}

/// 解开以后也不能超过 `limit`，不然很小的一个包能占满内存
pub(super) fn unzip(bytes: &[u8], limit: usize) -> Result<Vec<u8>, CallError> {
    let mut plain = Vec::new();
    flate2::read::MultiGzDecoder::new(bytes)
        .take(limit as u64 + 1)
        .read_to_end(&mut plain)?;
    if plain.len() > limit {
        return Err("response body is too large".into());
    }
    Ok(plain)
}

/// 按 Content-Type 写的编码读成文字，没写时是 UTF-8。后一个值表示写回去还是不是一样的内容
pub(super) fn decode(bytes: &[u8], kind: &str) -> (String, bool) {
    let encoding = charset(kind).unwrap_or(UTF_8);
    let plain = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let (text, broken) = encoding.decode_without_bom_handling(plain);
    let lossless = encoding == UTF_8 && !broken && plain.len() == bytes.len();
    (text.into_owned(), lossless)
}

fn charset(kind: &str) -> Option<&'static Encoding> {
    kind.split(';').skip(1).find_map(|part| {
        let (name, value) = part.split_once('=')?;
        let name = name.trim();
        name.eq_ignore_ascii_case("charset")
            .then(|| Encoding::for_label(value.trim().trim_matches('"').as_bytes()))?
    })
}
