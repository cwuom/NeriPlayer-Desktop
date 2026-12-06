//! DNS-SD TXT 记录（RFC 6763 §6）：每条是一个长度字节加 `key=value`

use std::collections::BTreeMap;

/// 编码后的整条记录长度要能放进 u16（DNSServiceRegister 的 txtLen）
pub fn encode(entries: &[(&str, &str)]) -> Result<Vec<u8>, String> {
    let mut record = Vec::new();
    for (key, value) in entries {
        let entry = format!("{key}={value}");
        let len = u8::try_from(entry.len())
            .map_err(|_| format!("TXT entry `{key}` exceeds 255 bytes"))?;
        record.push(len);
        record.extend_from_slice(entry.as_bytes());
    }
    u16::try_from(record.len()).map_err(|_| "TXT record exceeds 65535 bytes".to_string())?;
    Ok(record)
}

/// 键不区分大小写，同名键以第一条为准（RFC 6763 §6.4）；截断的尾部和非 UTF-8 的条目忽略
pub fn decode(record: &[u8]) -> BTreeMap<String, String> {
    let mut entries = BTreeMap::new();
    let mut rest = record;
    while let Some((&len, tail)) = rest.split_first() {
        let Some(entry) = tail.get(..usize::from(len)) else {
            break;
        };
        rest = &tail[entry.len()..];
        let (key, value) = match entry.iter().position(|byte| *byte == b'=') {
            Some(at) => (&entry[..at], &entry[at + 1..]),
            None => (entry, &[][..]),
        };
        if let (Ok(key), Ok(value)) = (std::str::from_utf8(key), std::str::from_utf8(value)) {
            if !key.is_empty() {
                entries
                    .entry(key.to_ascii_lowercase())
                    .or_insert_with(|| value.to_string());
            }
        }
    }
    entries
}

#[cfg(test)]
mod tests {
    use super::{decode, encode};

    #[test]
    fn round_trips_entries_with_multibyte_values() {
        let record = encode(&[("room", "r-1"), ("name", "客厅"), ("version", "9")]).unwrap();
        let entries = decode(&record);
        assert_eq!(entries["room"], "r-1");
        assert_eq!(entries["name"], "客厅");
        assert_eq!(entries["version"], "9");
    }

    #[test]
    fn rejects_entries_longer_than_one_length_byte() {
        let fits = "x".repeat(250);
        assert!(encode(&[("name", fits.as_str())]).is_ok());
        let long = "x".repeat(251);
        assert!(encode(&[("name", long.as_str())]).is_err());
    }

    #[test]
    fn keeps_the_first_key_and_ignores_truncated_or_invalid_entries() {
        let mut record = vec![6];
        record.extend_from_slice(b"Room=a");
        record.push(6);
        record.extend_from_slice(b"room=b");
        record.push(4);
        record.extend_from_slice(b"=bad");
        record.push(3);
        record.extend_from_slice(&[b'k', b'=', 0xff]);
        record.push(4);
        record.extend_from_slice(b"flag");
        record.push(9);
        record.extend_from_slice(b"cut");
        let entries = decode(&record);
        assert_eq!(entries.get("room").map(String::as_str), Some("a"));
        assert_eq!(entries.get("flag").map(String::as_str), Some(""));
        assert_eq!(entries.len(), 2);
    }
}
