use std::os::unix::net::UnixStream;
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

use zbus::blocking::fdo::PropertiesProxy;
use zbus::blocking::Proxy;
use zbus::names::InterfaceName;
use zbus::zvariant::OwnedValue;

use super::*;

const PLAYER: &str = "org.mpris.MediaPlayer2.Player";
const APPLICATION: &str = "org.mpris.MediaPlayer2";
const PATIENCE: Duration = Duration::from_secs(10);

/// 桌面环境一侧：经点对点连接访问真实的 D-Bus 接口，不需要会话总线
struct Desktop {
    connection: Connection,
    actions: Receiver<MediaAction>,
}

fn connect() -> (Mpris, Desktop) {
    let (server, client) = UnixStream::pair().expect("socket pair");
    let (sender, actions) = mpsc::channel();
    // 握手要两端同时进行
    let serving = std::thread::spawn(move || {
        let builder = Builder::unix_stream(server)
            .server(zbus::Guid::generate())
            .expect("server guid")
            .p2p();
        Mpris::serve(builder, sender).expect("serve MPRIS")
    });
    let connection = Builder::unix_stream(client)
        .p2p()
        .build()
        .expect("client connection");
    let session = serving.join().expect("server thread");
    (
        session,
        Desktop {
            connection,
            actions,
        },
    )
}

impl Desktop {
    fn proxy(&self, interface: &'static str) -> Proxy<'_> {
        zbus::blocking::proxy::Builder::new(&self.connection)
            .destination("org.mpris.MediaPlayer2.neri_player")
            .and_then(|builder| builder.path(OBJECT_PATH))
            .and_then(|builder| builder.interface(interface))
            .map(|builder| builder.cache_properties(zbus::proxy::CacheProperties::No))
            .and_then(|builder| builder.build())
            .expect("proxy")
    }

    fn get<T>(&self, property: &str) -> T
    where
        T: TryFrom<OwnedValue>,
        T::Error: Into<zbus::Error>,
    {
        self.proxy(PLAYER).get_property(property).expect("property")
    }

    fn call<B>(&self, method: &str, body: &B)
    where
        B: serde::Serialize + zbus::zvariant::DynamicType,
    {
        self.proxy(PLAYER)
            .call::<_, _, ()>(method, body)
            .expect("method call");
    }

    fn action(&self) -> MediaAction {
        self.actions.recv_timeout(PATIENCE).expect("action")
    }

    /// 收下一条 PropertiesChanged，返回变化的属性
    fn changes(&self) -> impl Iterator<Item = HashMap<String, OwnedValue>> + use<'_> {
        PropertiesProxy::builder(&self.connection)
            .destination("org.mpris.MediaPlayer2.neri_player")
            .and_then(|builder| builder.path(OBJECT_PATH))
            .and_then(|builder| builder.build())
            .expect("properties proxy")
            .receive_properties_changed()
            .expect("subscribe")
            .map(|signal| {
                let args = signal.args().expect("signal body");
                assert_eq!(
                    args.interface_name,
                    InterfaceName::try_from(PLAYER).unwrap()
                );
                args.changed_properties
                    .iter()
                    .map(|(name, value)| {
                        (
                            name.to_string(),
                            OwnedValue::try_from(value).expect("value"),
                        )
                    })
                    .collect()
            })
    }
}

fn track(title: &str, duration_ms: u64) -> TrackMetadata {
    TrackMetadata {
        id: format!("netease:{title}"),
        title: title.into(),
        artist: "Artist".into(),
        album: "Album".into(),
        cover_url: Some("https://example.com/cover.jpg".into()),
        duration_ms,
    }
}

fn progress(playing: bool, position_ms: u64) -> PlaybackProgress {
    PlaybackProgress {
        playing,
        position_ms,
        rate: 1.0,
    }
}

// 回归 #148：读到的永远是 1.0
#[test]
fn volume_reports_what_the_player_uses_and_notifies_clients() {
    let (mut session, desktop) = connect();
    let mut changes = desktop.changes();
    session.set_volume(0.3);
    let changed = changes.next().expect("notification");
    assert_eq!(f64::try_from(&changed["Volume"]).unwrap(), 0.3);
    assert_eq!(desktop.get::<f64>("Volume"), 0.3);

    // 音量没变就不打扰客户端：下一条通知直接是 0.8
    session.set_volume(0.3);
    session.set_volume(0.8);
    let changed = changes.next().expect("notification");
    assert_eq!(f64::try_from(&changed["Volume"]).unwrap(), 0.8);
}

// 回归 #148：写入被忽略，也没有 PropertiesChanged
#[test]
fn writing_the_volume_reaches_the_player_and_reads_back_at_once() {
    let (_session, desktop) = connect();
    let mut changes = desktop.changes();
    for (written, applied) in [(0.5, 0.5), (1.7, 1.0), (-0.2, 0.0)] {
        desktop
            .proxy(PLAYER)
            .set_property("Volume", written)
            .unwrap();
        assert_eq!(desktop.get::<f64>("Volume"), applied);
        assert_eq!(desktop.action(), MediaAction::SetVolume(applied));
        let changed = changes.next().expect("notification");
        assert_eq!(f64::try_from(&changed["Volume"]).unwrap(), applied);
    }
}

#[test]
fn a_volume_that_is_not_a_number_is_rejected() {
    let (_session, desktop) = connect();
    for value in [f64::NAN, f64::INFINITY] {
        assert!(desktop.proxy(PLAYER).set_property("Volume", value).is_err());
    }
    assert_eq!(desktop.get::<f64>("Volume"), 1.0);
    assert!(desktop.actions.try_recv().is_err());
}

#[test]
fn transport_methods_become_actions() {
    let (_session, desktop) = connect();
    for (method, action) in [
        ("Play", MediaAction::Play),
        ("Pause", MediaAction::Pause),
        ("PlayPause", MediaAction::Toggle),
        ("Stop", MediaAction::Pause),
        ("Next", MediaAction::Next),
        ("Previous", MediaAction::Previous),
    ] {
        desktop.call(method, &());
        assert_eq!(desktop.action(), action, "{method}");
    }
    let application = desktop.proxy(APPLICATION);
    application.call::<_, _, ()>("Raise", &()).unwrap();
    assert_eq!(desktop.action(), MediaAction::Raise);
    application.call::<_, _, ()>("Quit", &()).unwrap();
    assert_eq!(desktop.action(), MediaAction::Quit);
}

#[test]
fn playback_status_follows_the_player() {
    let (mut session, desktop) = connect();
    let mut changes = desktop.changes();
    assert_eq!(desktop.get::<String>("PlaybackStatus"), "Stopped");
    session.set_progress(progress(true, 0));
    session.set_progress(progress(true, 200));
    session.set_progress(progress(false, 400));
    session.stop();
    session.stop();
    session.set_progress(progress(true, 0));
    for status in ["Playing", "Paused", "Stopped", "Playing"] {
        let changed = changes.next().expect("notification");
        assert_eq!(changed.len(), 1);
        assert_eq!(
            <&str>::try_from(&changed["PlaybackStatus"]).unwrap(),
            status
        );
    }
}

#[test]
fn metadata_describes_the_current_track() {
    let (mut session, desktop) = connect();
    let empty: HashMap<String, OwnedValue> = desktop.get("Metadata");
    assert!(empty.is_empty());

    session.set_track(&track("Song", 180_000));
    let metadata: HashMap<String, OwnedValue> = desktop.get("Metadata");
    assert_eq!(<&str>::try_from(&metadata["xesam:title"]).unwrap(), "Song");
    assert_eq!(<&str>::try_from(&metadata["xesam:album"]).unwrap(), "Album");
    assert_eq!(metadata["xesam:artist"].value_signature(), "as");
    assert_eq!(metadata["mpris:trackid"].value_signature(), "o");
    assert_eq!(
        i64::try_from(&metadata["mpris:length"]).unwrap(),
        180_000_000
    );
    assert_eq!(
        <&str>::try_from(&metadata["mpris:artUrl"]).unwrap(),
        "https://example.com/cover.jpg",
    );

    // 时长未知时不能报 0，否则进度条显示成已经播完
    session.set_track(&track("Live", 0));
    let live: HashMap<String, OwnedValue> = desktop.get("Metadata");
    assert!(!live.contains_key("mpris:length"));
    assert_ne!(live["mpris:trackid"], metadata["mpris:trackid"]);
}

#[test]
fn a_jump_in_position_emits_seeked() {
    let (mut session, desktop) = connect();
    let player = desktop.proxy(PLAYER);
    let mut seeked = player.receive_signal("Seeked").unwrap();
    session.set_track(&track("Song", 180_000));
    session.set_progress(progress(true, 0));
    session.set_progress(progress(true, 90_000));
    let position: i64 = seeked.next().expect("signal").body().deserialize().unwrap();
    assert_eq!(position, 90_000_000);
    assert!(desktop.get::<i64>("Position") >= 90_000_000);
}

#[test]
fn relative_seeks_are_resolved_against_the_current_position() {
    let (mut session, desktop) = connect();
    session.set_track(&track("Song", 180_000));
    session.set_progress(progress(false, 60_000));
    for (offset, action) in [
        (5_000_000_i64, MediaAction::SeekTo(65_000)),
        (-5_000_000, MediaAction::SeekTo(55_000)),
        (-90_000_000, MediaAction::SeekTo(0)),
        (i64::MIN, MediaAction::SeekTo(0)),
        (i64::MAX, MediaAction::Next),
    ] {
        desktop.call("Seek", &(offset,));
        assert_eq!(desktop.action(), action, "{offset}");
    }
}

#[test]
fn absolute_seeks_ignore_stale_tracks_and_positions_outside_the_track() {
    let (mut session, desktop) = connect();
    let track_id = || {
        let metadata: HashMap<String, OwnedValue> = desktop.get("Metadata");
        OwnedObjectPath::try_from(metadata["mpris:trackid"].try_clone().unwrap()).unwrap()
    };
    session.set_track(&track("Old", 180_000));
    let stale = track_id();
    session.set_track(&track("New", 60_000));
    let current = track_id();
    for (id, position) in [
        (&stale, 1_000_000_i64),
        (&current, -1),
        (&current, 60_000_001),
    ] {
        desktop.call("SetPosition", &(id, position));
    }
    desktop.call("SetPosition", &(&current, 30_000_000_i64));
    // 前三次都被忽略，第一个动作就是有效的那次
    assert_eq!(desktop.action(), MediaAction::SeekTo(30_000));
}

#[test]
fn the_playback_rate_is_reported_but_cannot_be_changed() {
    let (mut session, desktop) = connect();
    session.set_progress(PlaybackProgress {
        rate: 1.5,
        ..progress(true, 0)
    });
    desktop.proxy(PLAYER).set_property("Rate", 3.0).unwrap();
    assert_eq!(desktop.get::<f64>("Rate"), 1.5);
    assert_eq!(desktop.get::<f64>("MinimumRate"), 1.0);
    assert_eq!(desktop.get::<f64>("MaximumRate"), 1.5);
}

#[test]
fn the_application_interface_points_to_the_desktop_file() {
    let (_session, desktop) = connect();
    let application = desktop.proxy(APPLICATION);
    assert_eq!(
        application.get_property::<String>("Identity").unwrap(),
        "NeriPlayer",
    );
    assert!(application.get_property::<bool>("CanRaise").unwrap());
    assert!(!application.get_property::<bool>("HasTrackList").unwrap());
    assert_eq!(desktop_entry(None), "NeriPlayer");
    assert_eq!(
        desktop_entry(Some("moe.ouom.neriplayer.desktop".into())),
        "moe.ouom.neriplayer.desktop",
    );
}

#[test]
fn updated_details_of_the_same_track_are_not_a_new_track() {
    let (mut session, desktop) = connect();
    session.set_track(&track("Song", 0));
    session.set_progress(progress(false, 42_000));
    let before: HashMap<String, OwnedValue> = desktop.get("Metadata");
    session.set_track(&TrackMetadata {
        duration_ms: 180_000,
        ..track("Song", 0)
    });
    let after: HashMap<String, OwnedValue> = desktop.get("Metadata");
    assert_eq!(after["mpris:trackid"], before["mpris:trackid"]);
    assert_eq!(i64::try_from(&after["mpris:length"]).unwrap(), 180_000_000);
    assert_eq!(desktop.get::<i64>("Position"), 42_000_000);
}

#[test]
fn single_precision_volumes_are_reported_without_noise() {
    assert_eq!(normalize_volume(f64::from(0.3_f32)), 0.3);
    assert_eq!(normalize_volume(f64::from(0.07_f32)), 0.07);
    assert_eq!(normalize_volume(1.5), 1.0);
}
