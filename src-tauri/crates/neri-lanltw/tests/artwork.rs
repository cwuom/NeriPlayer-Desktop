use neri_lanltw::{
    artwork::{lan_shared_cover_url, queue_artwork_id, queue_artwork_references},
    model::{LanQueueEntry, LanQueueState, LanTrack},
};

fn track(channel: &str, cover: Option<&str>) -> LanTrack {
    LanTrack {
        stable_key: format!("{channel}:1"),
        channel_id: channel.into(),
        audio_id: "1".into(),
        name: "Song".into(),
        artist: "Artist".into(),
        cover_url: cover.map(str::to_owned),
        ..LanTrack::default()
    }
}

#[test]
fn public_provider_covers_and_netease_dimensions_survive_sharing() {
    for (channel, url) in [
        ("netease", "https://p1.music.126.net/cover.jpg"),
        (
            "netease",
            "https://p1.music.126.net/cover.jpg?param=300y300",
        ),
        (
            "netease",
            "https://p1.music.126.net/cover.jpg?param=1024y1024",
        ),
        (
            "bilibili",
            "https://i0.hdslb.com/bfs/archive/cover.jpg@192w_108h_1c.webp",
        ),
        (
            "bilibili",
            "https://p1.biliimg.com/cover.png@128w_128h_1c.webp",
        ),
        (
            "youtubeMusic",
            "https://i.ytimg.com/vi/OvLE3VQ18UY/hqdefault.jpg",
        ),
        (
            "youtubeMusic",
            "https://lh3.googleusercontent.com/abc123=w226-h226-l90-rj",
        ),
        ("youtubeMusic", "https://yt3.ggpht.com/avatar=s88"),
        ("netease", "HTTPS://P1.MUSIC.126.NET:0443/封面%20图.JPG"),
    ] {
        assert_eq!(
            lan_shared_cover_url(&track(channel, Some(url))).as_deref(),
            Some(url)
        );
    }
}

#[test]
fn public_provider_http_and_protocol_relative_covers_use_https() {
    for (channel, input, output) in [
        (
            "netease",
            "HTTP://p1.music.126.net/cover.jpg?param=300y300",
            "https://p1.music.126.net/cover.jpg?param=300y300",
        ),
        (
            "bilibili",
            "http://i0.hdslb.com/bfs/archive/cover.jpg",
            "https://i0.hdslb.com/bfs/archive/cover.jpg",
        ),
        (
            "bilibili",
            "//i0.hdslb.com/bfs/archive/cover.jpg",
            "https://i0.hdslb.com/bfs/archive/cover.jpg",
        ),
    ] {
        assert_eq!(
            lan_shared_cover_url(&track(channel, Some(input))).as_deref(),
            Some(output)
        );
    }
}

#[test]
fn local_server_and_mismatched_provider_references_are_rejected() {
    for (channel, url) in [
        ("local", "https://p1.music.126.net/cover.jpg"),
        ("subsonic", "https://p1.music.126.net/cover.jpg"),
        ("netease", "file:///storage/emulated/0/Music/cover.jpg"),
        ("netease", "content://media/external/images/12"),
        ("netease", "/storage/emulated/0/Music/cover.jpg"),
        ("netease", "https://192.168.1.4/cover.jpg"),
        ("netease", "https://127.0.0.1/cover.jpg"),
        ("netease", "https://neri-server.invalid/v1/profile/cover/id"),
        ("netease", "https://i0.hdslb.com/cover.jpg"),
        ("bilibili", "https://p1.music.126.net/cover.jpg"),
        ("youtubeMusic", "https://example.com/cover.jpg"),
    ] {
        assert_eq!(
            lan_shared_cover_url(&track(channel, Some(url))),
            None,
            "{url}"
        );
    }
}

#[test]
fn credentials_signed_queries_fragments_and_authority_tricks_are_rejected() {
    for url in [
        "https://user:secret@p1.music.126.net/cover.jpg",
        "https://@p1.music.126.net/cover.jpg",
        "https://p1.music.126.net/cover.jpg#private",
        "https://p1.music.126.net/cover.jpg#",
        "https://p1.music.126.net/cover.jpg?token=secret",
        "https://p1.music.126.net/cover.jpg?param=300y300&token=secret",
        "https://p1.music.126.net/cover.jpg?param=300y300&param=1024y1024",
        "https://p1.music.126.net/cover.jpg?param=secret",
        "https://p1.music.126.net/cover.jpg?param=0300y300",
        "https://p1.music.126.net/cover.jpg?param=10000y300",
        "http://private.example/cover.jpg",
        "//private.example/cover.jpg",
        "https://p1.music.126.net.evil.example/cover.jpg",
        "https://evilmusic.126.net/cover.jpg",
        "https://p1.music.126.net:8443/cover.jpg",
        "https://p1.music.126.net./cover.jpg",
        "https://p1.music.126.net\\@127.0.0.1/cover.jpg",
    ] {
        assert_eq!(
            lan_shared_cover_url(&track("netease", Some(url))),
            None,
            "{url}"
        );
    }
    for (channel, url) in [
        ("bilibili", "https://i0.hdslb.com/cover.jpg?auth_key=secret"),
        (
            "youtubeMusic",
            "https://i.ytimg.com/vi/id/hqdefault.jpg?signature=secret",
        ),
        (
            "youtubeMusic",
            "https://lh3.googleusercontent.com/cover?access_token=secret",
        ),
    ] {
        assert_eq!(
            lan_shared_cover_url(&track(channel, Some(url))),
            None,
            "{url}"
        );
    }
}

#[test]
fn audio_and_non_image_resources_are_rejected() {
    for (channel, url) in [
        ("netease", "https://m701.music.126.net/song.flac"),
        (
            "bilibili",
            "https://aisubtitle.hdslb.com/bfs/subtitle/zh.json",
        ),
        ("youtubeMusic", "https://i.ytimg.com/api/player"),
        (
            "youtubeMusic",
            "https://lh3.googleusercontent.com/private/song.mp3",
        ),
    ] {
        assert_eq!(
            lan_shared_cover_url(&track(channel, Some(url))),
            None,
            "{url}"
        );
    }
}

#[test]
fn missing_malformed_and_overlong_references_are_rejected() {
    for url in [
        None,
        Some(""),
        Some(" "),
        Some("https://p1.music.126.net/cover.jpg\n"),
        Some("not a URL"),
        Some("https://p1.music.126.net/%xx.jpg"),
    ] {
        assert_eq!(lan_shared_cover_url(&track("netease", url)), None);
    }
    let prefix = "https://p1.music.126.net/";
    let name = "a".repeat(2048 - prefix.len() - ".jpg".len());
    let maximum = format!("{prefix}{name}.jpg");
    assert_eq!(
        lan_shared_cover_url(&track("netease", Some(&maximum))),
        Some(maximum)
    );
    assert_eq!(
        lan_shared_cover_url(&track("netease", Some(&format!("{prefix}{name}a.jpg")))),
        None
    );
}

#[test]
fn queue_artwork_id_matches_java_namespace_free_md5() {
    let url = "https://p1.music.126.net/a.jpg";
    let java_id = "9db4124a-3fb2-33d0-bcee-50549c3a12bd";
    assert_eq!(queue_artwork_id(url), java_id);
    let multiblock = format!("https://p1.music.126.net/{}.jpg", "a".repeat(100));
    assert_eq!(
        queue_artwork_id(&multiblock),
        "0c13a170-35eb-3262-8a97-3f267c02abf7"
    );
    let queue = LanQueueState {
        entries: [
            ("netease", "http://p1.music.126.net/a.jpg"),
            ("netease", url),
            ("local", url),
            ("netease", "https://p1.music.126.net/a.jpg?token=secret"),
        ]
        .into_iter()
        .enumerate()
        .map(|(id, (channel, cover))| LanQueueEntry {
            id: id.to_string(),
            track: track(channel, Some(cover)),
        })
        .collect(),
        ..LanQueueState::default()
    };
    let refs = queue_artwork_references(&queue);
    assert_eq!(refs.len(), 1);
    assert_eq!(refs.get(java_id).map(String::as_str), Some(url));
}
