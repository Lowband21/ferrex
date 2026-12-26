use super::*;
use ferrex_remote_core::{
    hub::PartyGrant,
    party::{PARTY_VERSION, PartyHealth, PartyMedia, PartyRequest},
};

async fn ready(
    hub: &RemoteHub,
    registration: &Registration,
    room: Uuid,
    media: &PartyMedia,
    host: bool,
) -> Incoming {
    let name = Text::new("Screen").unwrap();
    let hello = Hello {
        protocol: PROTOCOL,
        party_version: Some(PARTY_VERSION),
        run: Uuid::new_v4(),
        roles: Limited::new(vec![LinkRole::Controller, LinkRole::Output])
            .unwrap(),
        platform: name.clone(),
        caps: Caps {
            video: true,
            audio: true,
        },
        state: DeviceState {
            name: name.clone(),
            accepts_remote_start: true,
            background: false,
            volume_ppm: 1_000_000,
            session: None,
            last_intents: Limited::default(),
        },
    };
    let mut incoming = hub.attach(registration, hello).await.unwrap();
    let event = |request| Event::Frame {
        link: registration.link,
        frame: ClientFrame::Intent {
            id: Uuid::new_v4(),
            intent: Intent::Party { request },
        },
    };
    let request = if host {
        PartyRequest::Create {
            target: media.target(),
            position_us: 12_345_678,
            shared: false,
        }
    } else {
        PartyRequest::JoinOwn { room }
    };
    assert!(hub.event(event(request)).await);
    let check =
        tokio::time::timeout(Duration::from_secs(2), incoming.checks.recv())
            .await
            .unwrap()
            .unwrap();
    assert!(
        hub.event(Event::PartyAccess {
            link: registration.link,
            check,
            grant: Some(Box::new(PartyGrant {
                live: None,
                media: Some(media.clone()),
                page: None,
                channel: None,
                position_us: 0,
                visible: vec![],
                can_host: true,
                can_join: true,
                name,
                member: Uuid::new_v4(),
                room,
                code: Text::new("ABCD23").unwrap(),
            })),
        })
        .await
    );
    assert!(
        hub.event(event(PartyRequest::Report {
            room,
            revision: 1,
            health: PartyHealth::Ready,
        }))
        .await
    );
    incoming
}

#[tokio::test]
async fn story_party_is_read_only_and_observes_terminal_marks_before_events() {
    let hub = RemoteHub::spawn();
    let account_id = Uuid::new_v4();
    let register = |login| {
        hub.register(
            DeviceKey {
                account_id,
                client_device_id: Uuid::new_v4(),
            },
            login,
        )
    };
    let host_login = Uuid::new_v4();
    let guest_login = Uuid::new_v4();
    let host = register(host_login);
    let guest = register(guest_login);
    let room = Uuid::new_v4();
    let media = PartyMedia {
        item: Uuid::new_v4(),
        file: Uuid::new_v4(),
        episode: false,
        title: Text::new("Film").unwrap(),
        duration_us: Some(60_000_000),
    };
    let mut a = ready(&hub, &host, room, &media, true).await;
    assert!(hub.story_party(host.key).await.is_none());
    let mut b = ready(&hub, &guest, room, &media, false).await;
    let first = hub.story_party(host.key).await.unwrap();
    assert_eq!(first.host, host.key);
    assert!(first.admits(host.key, host_login));
    assert!(first.admits(guest.key, guest_login));
    assert!(!first.admits(guest.key, host_login));
    assert!(!first.admits(guest.key, Uuid::new_v4()));
    assert_eq!(first.file_id, media.file);
    assert_eq!(first.position_ms, 12_345);
    while a.commands.try_recv().is_ok() {}
    while b.commands.try_recv().is_ok() {}
    assert_eq!(hub.story_party(guest.key).await, Some(first.clone()));
    assert!(a.commands.is_empty() && b.commands.is_empty());
    assert!(
        hub.story_party(DeviceKey {
            account_id: Uuid::new_v4(),
            ..host.key
        })
        .await
        .is_none()
    );

    // All public roster and timing fields can be identical after a reconnect.
    let replacement = hub.register(guest.key, guest_login);
    let _next = ready(&hub, &replacement, room, &media, false).await;
    let resumed = hub.story_party(host.key).await.unwrap();
    assert_eq!(first.members, resumed.members);
    assert_eq!(first.revision, resumed.revision);
    assert!(resumed.admits(guest.key, guest_login));
    assert_ne!(first, resumed);

    // Simulate the window after a committed revocation marks a link but
    // before the actor has processed its wakeup.
    replacement.terminal.send_replace(Some(ErrorCode::Revoked));
    assert!(hub.story_party(host.key).await.is_none());
    hub.shutdown();
}

#[tokio::test]
async fn story_party_does_not_wait_behind_a_full_command_queue() {
    let (hub, _pending, _) = RemoteHub::congested_for_test();
    assert!(
        hub.story_party(DeviceKey {
            account_id: Uuid::new_v4(),
            client_device_id: Uuid::new_v4(),
        })
        .await
        .is_none()
    );
}
