use std::collections::HashMap;

use uuid::Builder;

use crate::model::{kotlin_len, LanQueueState, LanTrack};

mod md5;

pub const MAX_QUEUE_ARTWORK_BYTES: usize = 256 * 1024;
const MAX_URL_LENGTH: usize = 2048;

pub fn lan_shared_cover_url(track: &LanTrack) -> Option<String> {
    let domains: &[&str] = match track.channel_id.as_str() {
        "netease" => &["music.126.net"],
        "bilibili" => &["hdslb.com", "biliimg.com"],
        "youtubeMusic" => &["ytimg.com", "googleusercontent.com", "ggpht.com"],
        _ => return None,
    };
    let reference = track.cover_url.as_deref()?;
    if !(1..=MAX_URL_LENGTH).contains(&kotlin_len(reference)) {
        return None;
    }
    let url = if reference.starts_with("//") {
        format!("https:{reference}")
    } else if reference
        .get(..7)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("http://"))
    {
        format!("https://{}", &reference[7..])
    } else {
        reference.to_owned()
    };
    if kotlin_len(&url) > MAX_URL_LENGTH || url.contains('#') {
        return None;
    }
    let (scheme, rest) = url.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("https") {
        return None;
    }
    let (resource, query) = rest
        .split_once('?')
        .map_or((rest, None), |(path, query)| (path, Some(query)));
    let path_start = resource.find('/')?;
    let (authority, path) = resource.split_at(path_start);
    let host = artwork_host(authority)?;
    if !domains.iter().any(|domain| host_matches(&host, domain)) || !valid_raw_path(path) {
        return None;
    }
    let google_image = track.channel_id == "youtubeMusic"
        && (host_matches(&host, "googleusercontent.com") || host_matches(&host, "ggpht.com"));
    if !(image_path(path) || google_image && google_image_path(path)) {
        return None;
    }
    if query.is_some_and(|query| track.channel_id != "netease" || !netease_thumbnail_query(query)) {
        return None;
    }
    Some(url)
}

fn artwork_host(authority: &str) -> Option<String> {
    let (host, port) = authority.split_once(':').unwrap_or((authority, ""));
    if !port.is_empty()
        && (!port.bytes().all(|byte| byte.is_ascii_digit()) || port.parse::<u32>() != Ok(443))
    {
        return None;
    }
    let valid_labels = host.split('.').all(|label| {
        let bytes = label.as_bytes();
        bytes.first().is_some_and(u8::is_ascii_alphanumeric)
            && bytes.last().is_some_and(u8::is_ascii_alphanumeric)
            && bytes
                .iter()
                .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'-')
    });
    valid_labels.then(|| host.to_ascii_lowercase())
}

fn host_matches(host: &str, domain: &str) -> bool {
    host == domain
        || host
            .strip_suffix(domain)
            .is_some_and(|prefix| prefix.ends_with('.'))
}

fn valid_raw_path(path: &str) -> bool {
    let mut chars = path.chars();
    while let Some(value) = chars.next() {
        if value == '%' {
            if !(0..2).all(|_| chars.next().is_some_and(|digit| digit.is_ascii_hexdigit())) {
                return false;
            }
        } else if value.is_ascii() {
            if !value.is_ascii_alphanumeric() && !"/-_.!~*'();:@&=+$,".contains(value) {
                return false;
            }
        } else if value.is_whitespace() || value.is_control() {
            return false;
        }
    }
    true
}

fn image_path(path: &str) -> bool {
    image_extension(path)
        || path.rsplit_once('@').is_some_and(|(file, suffix)| {
            !suffix.is_empty()
                && image_extension(file)
                && suffix.chars().all(|value| {
                    ascii_image_case(value).is_ascii_alphanumeric() || "_-.".contains(value)
                })
        })
}

fn image_extension(path: &str) -> bool {
    path.rsplit_once('.').is_some_and(|(_, extension)| {
        let extension: String = extension.chars().map(ascii_image_case).collect();
        matches!(
            extension.as_str(),
            "jpg" | "jpeg" | "png" | "webp" | "gif" | "avif"
        )
    })
}

fn ascii_image_case(value: char) -> char {
    match value {
        'İ' | 'ı' => 'i',
        'ſ' => 's',
        'K' => 'k',
        _ => value.to_ascii_lowercase(),
    }
}

fn google_image_path(path: &str) -> bool {
    fn segment(value: &str) -> bool {
        !value.is_empty()
            && value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
    }
    let Some(path) = path.strip_prefix('/') else {
        return false;
    };
    let (base, last) = path
        .rsplit_once('/')
        .map_or((None, path), |(base, last)| (Some(base), last));
    base.is_none_or(|base| base.split('/').all(segment))
        && match last.split_once('=') {
            Some((image, size)) => segment(image) && segment(size),
            None => segment(last),
        }
}

fn netease_thumbnail_query(query: &str) -> bool {
    fn dimension(value: &str) -> bool {
        (1..=4).contains(&value.len())
            && !value.starts_with('0')
            && value.bytes().all(|byte| byte.is_ascii_digit())
    }
    query
        .strip_prefix("param=")
        .and_then(|query| query.split_once('y'))
        .is_some_and(|(width, height)| dimension(width) && dimension(height))
}

pub fn queue_artwork_id(url: &str) -> String {
    // Java 按原始引用计算 MD5，UUID 的命名空间不会进入摘要
    let name = format!("lan-queue-artwork:{url}");
    Builder::from_md5_bytes(md5::digest(name.as_bytes()))
        .into_uuid()
        .to_string()
}

pub fn queue_artwork_references(queue: &LanQueueState) -> HashMap<String, String> {
    queue
        .entries
        .iter()
        .filter_map(|entry| lan_shared_cover_url(&entry.track))
        .map(|url| (queue_artwork_id(&url), url))
        .collect()
}
