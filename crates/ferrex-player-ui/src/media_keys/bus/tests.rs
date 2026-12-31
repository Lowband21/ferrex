use super::super::{Binding, Control};
use super::*;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use uuid::Uuid;

fn example() -> Now {
    Now {
        binding: Binding {
            account: Some(Uuid::new_v4()),
            attempt: 1,
            generation: 1,
            catalog: Some(Uuid::new_v4()),
        },
        token: Uuid::new_v4(),
        title: Some(Arc::from("Round trip")),
        paused: false,
        position: 10_000_000,
        read: Instant::now(),
        duration: Some(20_000_000),
        rate: 1.,
        volume: 0.5,
        seek: true,
        speed: true,
        next: true,
        previous: false,
    }
}

#[test]
fn only_the_live_occurrence_accepts_controls() {
    use crate::domains::player::messages::PlayerMessage;
    let mut now = example();
    let (tx, rx) = watch::channel(Some(now.clone()));
    let (controls, mut requests) = mpsc::channel(8);
    let mut player = Player { feed: rx, controls };
    player.previous().unwrap();
    player
        .set_position(ObjectPath::try_from("/old").unwrap(), 1_000_000)
        .unwrap();
    player.set_position(track_id(&now), -1).unwrap();
    player.set_position(track_id(&now), 20_000_001).unwrap();
    assert!(requests.try_recv().is_err());
    player.set_position(track_id(&now), 15_000_000).unwrap();
    let seek = requests.try_recv().unwrap();
    assert!(
        matches!(now.accept(seek),Some(PlayerMessage::SeekTo(time)) if time==Duration::from_secs(15))
    );
    now.seek = false;
    assert!(now.accept(seek).is_none());
    now.seek = true;
    player.play_pause().unwrap();
    let pause = requests.try_recv().unwrap();
    assert!(matches!(now.accept(pause), Some(PlayerMessage::Pause)));
    let delayed = Request {
        sent: Instant::now() - Duration::from_secs(5),
        ..pause
    };
    assert!(now.accept(delayed).is_none());
    let first = track_id(&now);
    now.token = Uuid::new_v4();
    assert!(now.accept(pause).is_none());
    tx.send_replace(Some(now.clone()));
    player.set_position(first, 2_000_000).unwrap();
    assert!(requests.try_recv().is_err());
    assert!(player.set_volume(f64::NAN).is_err());
    assert!(player.set_rate(f64::INFINITY).is_err());
    player.seek(i64::MAX).unwrap();
    assert!(matches!(
        requests.try_recv().unwrap().control,
        Control::Next
    ));
    tx.send_replace(None);
    assert!(player.play_pause().is_err());
    assert!(player.metadata().is_empty());
    assert_eq!(player.playback_status(), "Stopped");
}

#[test]
fn the_public_track_id_and_title_have_no_server_or_device_address() {
    let n = example();
    let value = metadata(&n);
    assert_eq!(value.len(), 3);
    let id = track_id(&n).to_string();
    assert!(!id.contains(&n.binding.account.unwrap().simple().to_string()));
    assert!(!id.contains(&n.binding.catalog.unwrap().simple().to_string()));
    for bad in [
        "file:///local",
        "/a/song.flac",
        "https://localhost/example",
        "Title\nline",
        "~/.data",
        "D:\\Audio",
    ] {
        assert!(super::super::safe_title(bad, None).is_none());
    }
    assert_eq!(
        super::super::safe_title("  Round trip ", None).as_deref(),
        Some("Round trip")
    );
}

#[test]
fn a_position_jump_is_distinct_from_playing_at_speed_or_a_new_track() {
    let mut old = example();
    old.rate = 1.5;
    let mut live = old.clone();
    live.read += Duration::from_secs(2);
    live.position += 3_000_000;
    assert!(!live.jumped(&old));
    live.position -= 1_000_000;
    assert!(live.jumped(&old));
    live.token = Uuid::new_v4();
    assert!(!live.jumped(&old));
    assert!(live.transport_changed(&old));
    live.paused = true;
    assert_eq!(live.at(live.read + Duration::from_secs(2)), live.position);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "only under an isolated dbus-run-session"]
async fn private_session_bus_reaches_the_normal_player_commands() {
    use zbus::{Connection, Proxy};
    assert_eq!(
        std::env::var("FERREX_TEST_PRIVATE_BUS").as_deref(),
        Ok("yes")
    );
    let now = example();
    let (tx, rx) = watch::channel(Some(now.clone()));
    let (controls, mut inputs) = mpsc::channel(5);
    let _service = connect(Player { feed: rx, controls }).await.unwrap();
    let client = Connection::session().await.unwrap();
    let name = bus_name();
    let proxy = Proxy::new(
        &client,
        name.as_str(),
        ROOT,
        "org.mpris.MediaPlayer2.Player",
    )
    .await
    .unwrap();
    let status: String = proxy.get_property("PlaybackStatus").await.unwrap();
    assert_eq!(status, "Playing");
    let labels: HashMap<String, OwnedValue> =
        proxy.get_property("Metadata").await.unwrap();
    assert_eq!(labels.len(), 3);
    proxy.set_property("Volume", 0.25_f64).await.unwrap();
    assert!(matches!(
        inputs.recv().await.unwrap().control,
        Control::Volume(0.25)
    ));
    proxy.set_property("Rate", 1.25_f64).await.unwrap();
    assert!(matches!(
        inputs.recv().await.unwrap().control,
        Control::Speed(1.25)
    ));
    assert!(proxy.set_property("Rate", 8.0_f64).await.is_err());
    assert!(inputs.try_recv().is_err());
    let _: () = proxy.call("Pause", &()).await.unwrap();
    assert!(matches!(
        inputs.recv().await.unwrap().control,
        Control::Pause
    ));
    let _: () = proxy
        .call("SetPosition", &(track_id(&now), 12_000_000i64))
        .await
        .unwrap();
    assert!(matches!(
        inputs.recv().await.unwrap().control,
        Control::Position(12_000_000)
    ));
    let next = Now {
        token: Uuid::new_v4(),
        ..now.clone()
    };
    tx.send_replace(Some(next));
    let _: () = proxy
        .call("SetPosition", &(track_id(&now), 13_000_000i64))
        .await
        .unwrap();
    assert!(inputs.try_recv().is_err());
    let _: () = proxy.call("Next", &()).await.unwrap();
    assert!(matches!(
        inputs.recv().await.unwrap().control,
        Control::Next
    ));
}
