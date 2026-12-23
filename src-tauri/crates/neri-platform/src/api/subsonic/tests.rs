use std::io;
use std::sync::Arc;
use std::time::Duration;

use neri_model::server_song::ServerResourceKind;
use neri_model::{ServerSongRef, TrackSource};
use parking_lot::Mutex;
use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::accounts::SecretStorage;
use super::client::signed_url_with_salt;
use super::cover::CoverReference;
use super::library::{AlbumOrder, BrowseRequest};
use super::lyrics::{ServerLyrics, TimedLine};
use super::resource;
use super::*;
use crate::api::transport::FallbackHttp;

const PASSWORD: &str = "sesame";

#[derive(Clone, Default)]
struct MemorySecrets {
    value: Arc<Mutex<Option<String>>>,
    unreadable: Arc<Mutex<bool>>,
    read_only: Arc<Mutex<bool>>,
}

impl SecretStorage for MemorySecrets {
    fn read(&self) -> io::Result<Option<String>> {
        if *self.unreadable.lock() {
            return Err(io::Error::other("locked"));
        }
        Ok(self.value.lock().clone())
    }

    fn write(&self, value: &str) -> bool {
        if *self.read_only.lock() {
            return false;
        }
        *self.value.lock() = Some(value.to_owned());
        true
    }
}

fn account(base_url: &str) -> Credentials {
    Credentials {
        profile: ServerProfile::draft("Home", base_url, "joe").unwrap(),
        password: PASSWORD.into(),
    }
}

fn store_with(credentials: &Credentials) -> Arc<AccountStore> {
    let store = Arc::new(AccountStore::new(Box::new(MemorySecrets::default())));
    store.add(credentials.clone()).unwrap();
    store
}

struct Reply {
    status: &'static str,
    headers: String,
    body: Vec<u8>,
    delay: Duration,
}

impl Reply {
    fn new(status: &'static str, content_type: &str, body: impl Into<Vec<u8>>) -> Self {
        Self {
            status,
            headers: format!("Content-Type: {content_type}\r\n"),
            body: body.into(),
            delay: Duration::ZERO,
        }
    }

    fn json(body: Value) -> Self {
        Self::new("200 OK", "application/json", body.to_string())
    }

    fn ok(mut fields: Value) -> Self {
        fields["status"] = json!("ok");
        Self::json(json!({ "subsonic-response": fields }))
    }

    fn failed(code: i64) -> Self {
        Self::json(json!({ "subsonic-response": {
            "status": "failed",
            "error": { "code": code, "message": "secret detail" },
        }}))
    }
}

/// 收到的请求头全文，每次连接只处理一个请求
type Requests = Arc<Mutex<Vec<String>>>;

async fn server(respond: impl Fn(&str) -> Reply + Send + Sync + 'static) -> (String, Requests) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let requests: Requests = Arc::default();
    let seen = requests.clone();
    let respond = Arc::new(respond);
    tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let (seen, respond) = (seen.clone(), respond.clone());
            tokio::spawn(async move {
                let mut head = Vec::new();
                let mut buffer = [0u8; 2048];
                while !head.windows(4).any(|window| window == b"\r\n\r\n") {
                    match socket.read(&mut buffer).await {
                        Ok(0) | Err(_) => return,
                        Ok(read) => head.extend_from_slice(&buffer[..read]),
                    }
                }
                let head = String::from_utf8_lossy(&head).into_owned();
                let reply = respond(head.lines().next().unwrap_or_default());
                seen.lock().push(head);
                tokio::time::sleep(reply.delay).await;
                let response = format!(
                    "HTTP/1.1 {}\r\n{}Content-Length: {}\r\nConnection: close\r\n\r\n",
                    reply.status,
                    reply.headers,
                    reply.body.len()
                );
                let _ = socket.write_all(response.as_bytes()).await;
                let _ = socket.write_all(&reply.body).await;
            });
        }
    });
    (format!("http://{address}/music"), requests)
}

fn http() -> reqwest::Client {
    reqwest::Client::builder().no_proxy().build().unwrap()
}

fn client(credentials: &Credentials) -> SubsonicClient {
    SubsonicClient::new(
        FallbackHttp::new(&http(), "subsonic-test"),
        credentials.clone(),
    )
}

fn method_of(line: &str) -> &str {
    let path = line.split(['?', ' ']).nth(1).unwrap_or_default();
    path.rsplit('/')
        .next()
        .unwrap_or_default()
        .trim_end_matches(".view")
}

#[test]
fn signature_follows_the_subsonic_protocol() {
    // 协议文档里的例子：md5("sesame" + "c19b2d")
    let url = signed_url_with_salt(
        &account("https://music.example.com/navidrome"),
        "getSong",
        &[("id", "a&b")],
        "c19b2d",
    )
    .unwrap();
    assert_eq!(
        url.as_str(),
        "https://music.example.com/navidrome/rest/getSong.view?u=joe\
         &t=26719a1196d2a940705a59634eb18eab&s=c19b2d&v=1.16.1&c=NeriPlayer&f=json&id=a%26b"
    );
    assert!(!url.as_str().contains(PASSWORD));
}

#[test]
fn cover_references_match_android_and_reject_lookalikes() {
    let profile = account("https://music.example.com/navidrome").profile;
    let raw = CoverReference::create(&profile, "al-1_0").unwrap();
    let scope = profile.scope().unwrap();
    assert_eq!(
        raw,
        format!(
            "https://music.example.com/navidrome/rest/getCoverArt.view?id=al-1_0&size=600#neri-cover=v1:{scope}"
        )
    );
    let parsed = CoverReference::parse(&raw).unwrap();
    assert_eq!(parsed.cover_art_id, "al-1_0");
    assert!(parsed.belongs_to(&profile));

    let mut other = profile.clone();
    other.username = "ann".into();
    assert!(!parsed.belongs_to(&other));

    for broken in [
        raw.replace("size=600", "size=100"),
        raw.replace("&size=600", "&size=600&t=x"),
        raw.replace("getCoverArt", "stream"),
        raw.replace("neri-cover=v1:", "neri-cover=v2:"),
        raw.replace(&scope, "abc"),
        raw.replace("https://", "https://joe@"),
        raw.replace("id=al-1_0", "id="),
    ] {
        assert!(CoverReference::parse(&broken).is_none(), "{broken}");
    }
    assert!(CoverReference::is_marked(&raw));
    assert!(!CoverReference::is_marked("https://p1.music.126.net/a.jpg"));
    assert!(CoverReference::create(&profile, " ").is_none());
}

#[test]
fn accounts_survive_reload_and_guard_concurrent_edits() {
    let secrets = MemorySecrets::default();
    let original = account("https://music.example.com");
    let store = AccountStore::new(Box::new(secrets.clone()));
    store.add(original.clone()).unwrap();
    assert_eq!(
        store.add(original.clone()).unwrap_err().kind,
        FailureKind::ConfigChanged
    );

    let reloaded = AccountStore::new(Box::new(secrets.clone()));
    assert_eq!(
        reloaded.credentials(&original.profile.id).unwrap(),
        original
    );

    let renamed = Credentials {
        profile: original.profile.revised("Renamed").unwrap(),
        password: "changed".into(),
    };
    reloaded.update(renamed.clone(), 0).unwrap();
    assert!(!reloaded.is_current(&original.profile));
    assert_eq!(
        reloaded.update(renamed.clone(), 0).unwrap_err().kind,
        FailureKind::ConfigChanged
    );
    assert_eq!(
        reloaded
            .credentials_at(&original.profile.id, 0)
            .unwrap_err()
            .kind,
        FailureKind::ConfigChanged
    );
    assert_eq!(
        reloaded.credentials_at(&original.profile.id, 1).unwrap(),
        renamed
    );
    let mut moved = renamed.clone();
    moved.profile.base_url = "https://other.example.com/".into();
    assert_eq!(
        reloaded.update(moved, 1).unwrap_err().kind,
        FailureKind::ConfigChanged
    );

    reloaded.remove(&original.profile.id).unwrap();
    assert!(reloaded.profiles().unwrap().is_empty());
    assert_eq!(
        reloaded.credentials(&original.profile.id).unwrap_err().kind,
        FailureKind::AccountUnavailable
    );
}

/// 读不出来时不能当成没有账号，否则下一次保存会把原有账号全部覆盖掉
#[test]
fn storage_failures_never_replace_existing_accounts() {
    let secrets = MemorySecrets::default();
    let first = account("https://music.example.com");
    AccountStore::new(Box::new(secrets.clone()))
        .add(first.clone())
        .unwrap();

    *secrets.unreadable.lock() = true;
    let store = AccountStore::new(Box::new(secrets.clone()));
    let second = account("https://second.example.com");
    assert_eq!(store.profiles().unwrap_err().kind, FailureKind::Storage);
    assert_eq!(
        store.add(second.clone()).unwrap_err().kind,
        FailureKind::Storage
    );

    *secrets.unreadable.lock() = false;
    *secrets.read_only.lock() = true;
    assert_eq!(
        store.add(second.clone()).unwrap_err().kind,
        FailureKind::Storage
    );
    assert_eq!(
        store.profiles().unwrap(),
        std::slice::from_ref(&first.profile)
    );

    *secrets.read_only.lock() = false;
    store.add(second).unwrap();
    assert_eq!(store.profiles().unwrap().len(), 2);

    *secrets.value.lock() = Some("{\"version\":1,\"accounts\":[{\"password\":\"x\"}]}".into());
    let malformed = AccountStore::new(Box::new(secrets));
    assert_eq!(malformed.profiles().unwrap_err().kind, FailureKind::Storage);
}

#[test]
fn credentials_never_show_up_in_debug_output() {
    let credentials = account("https://music.example.com");
    let shown = format!("{credentials:?}");
    assert!(!shown.contains(PASSWORD) && !shown.contains("joe"));
}

#[tokio::test]
async fn browsing_maps_albums_songs_and_artists() {
    let (base, requests) = server(|line| match method_of(line) {
        "getAlbumList2" => Reply::ok(json!({ "albumList2": { "album": [
            { "id": "al", "name": "Album", "artist": "Artist", "coverArt": "al-1", "songCount": 2 },
        ]}})),
        "search3" => Reply::ok(json!({ "searchResult3": { "song": [
            { "id": "s1", "title": "Song", "artist": "Artist", "album": "Album", "duration": 200,
              "coverArt": "mf-1", "suffix": "flac", "contentType": "audio/flac", "bitRate": 900,
              "samplingRate": 44100, "bitDepth": 16, "channelCount": 2, "size": 1234,
              "artistId": "ar1", "artists": [{ "id": "ar2" }] },
            { "id": "s2", "coverArt": "null" },
        ]}})),
        "getArtists" => Reply::ok(json!({ "artists": { "index": [
            { "name": "A", "artist": [
                { "id": "ar1", "name": "Artist", "albumCount": 3,
                  "artistImageUrl": "https://img.example.com/a.jpg" },
                { "id": "ar2", "name": "Signed",
                  "artistImageUrl": "https://img.example.com/a.jpg?token=x" },
                { "id": "ar3", "name": "Plain",
                  "artistImageUrl": "http://img.example.com/a.jpg" },
            ]},
            { "name": "B", "artist": [{ "id": "ar1", "name": "Again" }] },
        ]}})),
        _ => Reply::failed(70),
    })
    .await;
    let credentials = account(&base);
    let client = client(&credentials);

    let page = client
        .browse(&BrowseRequest::Albums {
            order: AlbumOrder::Newest,
            offset: 30,
            size: 1,
        })
        .await
        .unwrap();
    assert!(page.has_more);
    assert_eq!(page.albums[0].name, "Album");
    assert_eq!(page.albums[0].song_count, 2);
    assert!(
        CoverReference::parse(page.albums[0].cover_url.as_deref().unwrap())
            .unwrap()
            .belongs_to(&credentials.profile)
    );

    let page = client
        .browse(&BrowseRequest::Songs {
            query: " a b ".into(),
            offset: 0,
            size: 500,
        })
        .await
        .unwrap();
    assert!(!page.has_more);
    let [song, bare] = page.songs.as_slice() else {
        panic!("two songs expected");
    };
    let reference = ServerSongRef::new(&credentials.profile.id, "s1");
    assert_eq!(song.id, reference.track_id());
    assert_eq!(song.source, TrackSource::Subsonic);
    assert_eq!((song.duration_ms, song.url.as_str()), (200_000, ""));
    assert_eq!(
        (bare.title.as_str(), bare.cover_url.as_deref()),
        ("s2", None)
    );
    let artwork = page.artist_artwork.unwrap();
    assert_eq!(artwork.get("ar1"), song.cover_url.as_ref());
    assert_eq!(artwork.get("ar2"), song.cover_url.as_ref());

    // 列表里已有格式信息，不再单独请求
    let details = client.audio_details(&reference, false).await.unwrap();
    assert_eq!(details.codec_label.as_deref(), Some("FLAC"));
    assert_eq!(
        (details.bitrate_kbps, details.sample_rate_hz, details.size),
        (Some(900), Some(44_100), Some(1_234))
    );

    let artists = client
        .browse(&BrowseRequest::Artists)
        .await
        .unwrap()
        .artists;
    assert_eq!(artists.len(), 3);
    assert_eq!(
        artists[0].cover_url.as_deref(),
        Some("https://img.example.com/a.jpg")
    );
    assert_eq!(artists[1].cover_url, None);
    // 界面放不出 http 图片，留空才轮得到歌曲封面
    assert_eq!(artists[2].cover_url, None);

    let requests = requests.lock();
    assert!(requests[0].contains("type=newest&offset=30&size=1"));
    assert!(requests[1].contains("query=a+b&songCount=500&albumCount=0&artistCount=0&songOffset=0"));
    assert_eq!(requests.len(), 3);
}

#[tokio::test]
async fn details_must_belong_to_the_requested_id() {
    let (base, _) = server(|line| match method_of(line) {
        "getAlbum" => Reply::ok(json!({ "album": { "id": "other", "song": [] } })),
        "getPlaylist" => Reply::ok(json!({ "playlist": {
            "id": "pl", "name": "Mix", "owner": "joe",
            "entry": [{ "id": "b" }, { "id": "a" }, { "id": "b" }],
        }})),
        "getStarred2" => Reply::ok(json!({ "starred2": {} })),
        "getArtist" => {
            Reply::ok(json!({ "artist": { "id": "ar", "album": [{ "name": "no id" }] } }))
        }
        _ => Reply::ok(json!({})),
    })
    .await;
    let client = client(&account(&base));
    let browse = |request: BrowseRequest| {
        let client = client.clone();
        async move { client.browse(&request).await }
    };

    let error = browse(BrowseRequest::Album { id: "al".into() })
        .await
        .unwrap_err();
    assert_eq!(error.kind, FailureKind::InvalidResponse);

    let page = browse(BrowseRequest::Playlist { id: "pl".into() })
        .await
        .unwrap();
    let titles: Vec<_> = page.songs.iter().map(|song| song.title.as_str()).collect();
    assert_eq!(titles, ["b", "a"]);
    assert!(page.albums[0].playlist);
    assert_eq!(page.albums[0].artist, "joe");

    assert!(browse(BrowseRequest::Favorites)
        .await
        .unwrap()
        .songs
        .is_empty());
    // 缺少容器或编号说明响应不完整，不能显示成空
    for request in [
        BrowseRequest::Artist { id: "ar".into() },
        BrowseRequest::Playlists,
        BrowseRequest::Artists,
    ] {
        let error = browse(request).await.unwrap_err();
        assert_eq!(error.kind, FailureKind::InvalidResponse);
    }
}

#[tokio::test]
async fn failures_carry_a_category_and_nothing_else() {
    for (reply, kind) in [
        (
            (|| Reply::failed(40)) as fn() -> Reply,
            FailureKind::Authentication,
        ),
        (|| Reply::failed(50), FailureKind::Forbidden),
        (
            || Reply::new("503 Unavailable", "text/html", "x"),
            FailureKind::Server,
        ),
        (
            || Reply::new("200 OK", "text/html", "<html>login</html>"),
            FailureKind::InvalidResponse,
        ),
        (
            || Reply::new("200 OK", "application/json", vec![b' '; 5 * 1024 * 1024]),
            FailureKind::InvalidResponse,
        ),
    ] {
        let (base, _) = server(move |_| reply()).await;
        let error = client(&account(&base)).ping().await.unwrap_err();
        assert_eq!(error.kind, kind);
        let shown = neri_common::error::AppError::from(error).to_string();
        assert_eq!(shown, format!("API error: subsonic:{}", kind.code()));
    }
}

#[tokio::test]
async fn slow_servers_time_out() {
    let (base, _) = server(|_| Reply {
        delay: Duration::from_secs(5),
        ..Reply::ok(json!({}))
    })
    .await;
    let error = client(&account(&base))
        .with_timeout(Duration::from_millis(100))
        .ping()
        .await
        .unwrap_err();
    assert_eq!(error.kind, FailureKind::Timeout);
}

#[tokio::test]
async fn results_are_dropped_when_the_account_changed_meanwhile() {
    let (base, _) = server(|_| Reply::ok(json!({}))).await;
    let credentials = account(&base);
    let store = store_with(&credentials);
    let client = client(&credentials).with_store(store.clone());
    client.ping().await.unwrap();

    let renamed = Credentials {
        profile: credentials.profile.revised("Renamed").unwrap(),
        ..credentials
    };
    store.update(renamed, 0).unwrap();
    assert_eq!(
        client.ping().await.unwrap_err().kind,
        FailureKind::AccountUnavailable
    );
}

/// 修改账号时用新信息登录，盯住的是还存着的那一份：验证期间它被移除，结果作废
#[tokio::test]
async fn verifying_an_edit_stops_once_the_saved_account_is_gone() {
    let (base, _) = server(|_| Reply::ok(json!({}))).await;
    let saved = account(&base);
    let store = store_with(&saved);
    let edited = Credentials {
        profile: saved.profile.revised("Renamed").unwrap(),
        ..saved.clone()
    };
    let client = client(&edited).with_guard(store.clone(), saved.profile.clone());
    client.ping().await.unwrap();

    store.remove(&saved.profile.id).unwrap();
    assert_eq!(
        client.ping().await.unwrap_err().kind,
        FailureKind::AccountUnavailable
    );
}

#[tokio::test]
async fn structured_lyrics_prefer_synced_lines_and_apply_the_offset() {
    let (base, requests) = server(|line| match method_of(line) {
        "getOpenSubsonicExtensions" => Reply::ok(json!({ "openSubsonicExtensions": [
            { "name": "songLyrics", "versions": [1] },
        ]})),
        "getLyricsBySongId" => Reply::ok(json!({ "lyricsList": { "structuredLyrics": [
            { "lang": "xxx", "synced": false, "line": [{ "value": "plain" }] },
            { "lang": "jpn", "synced": true, "line": [{ "start": 5, "value": "  " }] },
            { "lang": "eng", "synced": true, "offset": 500, "line": [
                { "start": 3000, "value": "two" },
                { "start": 200, "value": "one" },
                { "value": "no start" },
            ]},
        ]}})),
        _ => Reply::failed(70),
    })
    .await;
    let client = client(&account(&base));
    for _ in 0..2 {
        assert_eq!(
            client.lyrics("s", "Artist", "Song").await.unwrap(),
            ServerLyrics::Timed(vec![
                TimedLine {
                    start_ms: 0,
                    text: "one".into()
                },
                TimedLine {
                    start_ms: 2_500,
                    text: "two".into()
                },
            ])
        );
    }
    // 扩展信息只查一次
    assert_eq!(requests.lock().len(), 3);
}

#[tokio::test]
async fn servers_without_the_extension_use_the_title_lookup() {
    let (base, requests) = server(|line| match method_of(line) {
        "getOpenSubsonicExtensions" => Reply::new("404 Not Found", "text/plain", ""),
        "getLyrics" if line.contains("title=Song") => {
            Reply::ok(json!({ "lyrics": { "value": " [00:01.00]hi " } }))
        }
        _ => Reply::ok(json!({ "lyrics": {} })),
    })
    .await;
    let client = client(&account(&base));
    assert_eq!(
        client.lyrics("s", "", "Song").await.unwrap(),
        ServerLyrics::Text("[00:01.00]hi".into())
    );
    assert_eq!(
        client.lyrics("s", "Artist", "Other").await.unwrap(),
        ServerLyrics::None
    );
    assert_eq!(
        client.lyrics("s", " ", "").await.unwrap(),
        ServerLyrics::None
    );
    assert_eq!(requests.lock().len(), 3);
}

#[tokio::test]
async fn media_requests_are_signed_at_the_last_moment() {
    let (base, requests) = server(|_| Reply::new("200 OK", "audio/flac", "fLaC")).await;
    let credentials = account(&base);
    let store = store_with(&credentials);
    let song = ServerSongRef::new(&credentials.profile.id, "s 1");
    let response = resource::get_from(
        &store,
        &http(),
        &song.resource_url(ServerResourceKind::Stream),
        |request| {
            request
                .header("Range", "bytes=0-3")
                .header("Referer", "https://music.163.com")
                .header("Cookie", "MUSIC_U=x")
        },
    )
    .await
    .unwrap();
    assert_eq!(response.text().await.unwrap(), "fLaC");

    let cover = CoverReference::create(&credentials.profile, "al-1").unwrap();
    resource::get_from(&store, &http(), &cover, |request| request)
        .await
        .unwrap();

    let requests = requests.lock();
    let head = &requests[0];
    assert!(head.starts_with("GET /music/rest/stream.view?u=joe&t="));
    assert!(head.contains("&id=s+1&format=raw "));
    let lower = head.to_ascii_lowercase();
    assert!(lower.contains("range: bytes=0-3"));
    assert!(!lower.contains("referer") && !lower.contains("cookie"));
    assert!(requests[1].starts_with("GET /music/rest/getCoverArt.view?u=joe&t="));
    assert!(requests[1].contains("&id=al-1&size=600 "));
}

#[tokio::test]
async fn documents_are_never_accepted_as_media() {
    for (reply, kind) in [
        (
            (|| Reply::failed(70)) as fn() -> Reply,
            FailureKind::NotFound,
        ),
        (
            || {
                Reply::new(
                    "200 OK",
                    "text/xml; charset=utf-8",
                    r#"<subsonic-response status="failed"><error message="x" code="40"/></subsonic-response>"#,
                )
            },
            FailureKind::Authentication,
        ),
        (
            || Reply::new("200 OK", "text/html", "<html></html>"),
            FailureKind::InvalidResponse,
        ),
        (
            || Reply::new("401 Unauthorized", "audio/mpeg", ""),
            FailureKind::Authentication,
        ),
    ] {
        let (base, _) = server(move |_| reply()).await;
        let credentials = account(&base);
        let url = ServerSongRef::new(&credentials.profile.id, "s")
            .resource_url(ServerResourceKind::Download);
        let error = resource::get_from(&store_with(&credentials), &http(), &url, |request| request)
            .await
            .unwrap_err();
        assert_eq!(error.kind, kind);
    }
}

/// 重新下载前的确认：查得到资料不算，要真的拿到原文件的内容
#[tokio::test]
async fn a_download_is_only_confirmed_by_its_first_byte() {
    let refused: [(fn() -> Reply, FailureKind); 3] = [
        (|| Reply::failed(50), FailureKind::Forbidden),
        (
            || Reply::new("200 OK", "audio/flac", ""),
            FailureKind::NotFound,
        ),
        (
            || Reply::new("416 Range Not Satisfiable", "text/plain", "x"),
            FailureKind::NotFound,
        ),
    ];
    let probe = |reply: fn() -> Reply| async move {
        let (base, requests) = server(move |_| reply()).await;
        let credentials = account(&base);
        let url = ServerSongRef::new(&credentials.profile.id, "s")
            .resource_url(ServerResourceKind::Download);
        let result = resource::probe_from(&store_with(&credentials), &http(), &url).await;
        let head = requests.lock()[0].clone();
        assert!(head.starts_with("GET /music/rest/download.view?"));
        assert!(head.to_ascii_lowercase().contains("range: bytes=0-0"));
        result
    };
    for (reply, kind) in refused {
        assert_eq!(probe(reply).await.unwrap_err().kind, kind);
    }
    // 不认 Range 的服务器会直接给整个文件
    for status in ["206 Partial Content", "200 OK"] {
        let reply: fn() -> Reply = if status.starts_with("206") {
            || Reply::new("206 Partial Content", "audio/flac", "f")
        } else {
            || Reply::new("200 OK", "audio/flac", "fLaC")
        };
        probe(reply).await.unwrap();
    }
}

#[tokio::test]
async fn an_unsatisfiable_range_is_left_to_the_caller() {
    let (base, _) = server(|_| {
        let mut reply = Reply::new("416 Range Not Satisfiable", "text/plain", "");
        reply.headers.push_str("Content-Range: bytes */10\r\n");
        reply
    })
    .await;
    let credentials = account(&base);
    let url =
        ServerSongRef::new(&credentials.profile.id, "s").resource_url(ServerResourceKind::Stream);
    let response = resource::get_from(&store_with(&credentials), &http(), &url, |request| request)
        .await
        .unwrap();
    assert_eq!(response.status().as_u16(), 416);
}

#[test]
fn resources_of_removed_accounts_are_refused_before_sending() {
    let credentials = account("https://music.example.com");
    let store = store_with(&credentials);
    let url =
        ServerSongRef::new(&credentials.profile.id, "s").resource_url(ServerResourceKind::Stream);
    assert!(resource::outgoing(&store, &url).is_ok());
    store.remove(&credentials.profile.id).unwrap();
    assert_eq!(
        resource::outgoing(&store, &url).unwrap_err().kind,
        FailureKind::AccountUnavailable
    );
    assert_eq!(
        resource::outgoing(&store, "https://neri-server.invalid/v1/x/stream/y")
            .unwrap_err()
            .kind,
        FailureKind::InvalidInput
    );
    let plain = "https://m701.music.126.net/a.mp3";
    assert_eq!(resource::outgoing(&store, plain).unwrap(), plain);
}

#[test]
fn recorded_locations_carry_no_signature() {
    let signed = signed_url_with_salt(
        &account("https://music.example.com/x"),
        "download",
        &[("id", "a b")],
        "c19b2d",
    )
    .unwrap();
    let public = resource::public_location(&signed);
    assert_eq!(
        public,
        "https://music.example.com/x/rest/download.view?v=1.16.1&c=NeriPlayer&f=json&id=a+b"
    );
    let foreign = url::Url::parse("https://cdn.example.com/a.mp3?u=1&t=2&s=3").unwrap();
    assert_eq!(resource::public_location(&foreign), foreign.as_str());
}
