use ferrex_remote_core::{client::*, follow::*, wire::*};
use serde_json::{Value, json};
use uuid::Uuid;

fn context() -> RemoteContext {
    RemoteContext {
        server: "server-stable-identity".into(),
        account: Uuid::from_u128(1),
        epoch: 4,
        connection: 9,
    }
}
fn follow_context() -> FollowContext {
    FollowContext {
        remote: context(),
        session: SessionId(Uuid::from_u128(2)),
        owner_revision: OwnerRev::LOCAL,
        item: Uuid::from_u128(3),
        command: Uuid::from_u128(4),
    }
}
fn timeline() -> PlaybackTimeline {
    PlaybackTimeline {
        clock_id: Uuid::from_u128(5),
        anchor_us: 0,
        position_us: 10_000_000,
        rate_ppm: 1_000_000,
    }
}
fn device() -> Device {
    let frame: ServerFrame = serde_json::from_value(
        serde_json::from_str::<Vec<Value>>(include_str!(
            "../../../fixtures/remote/server-v1.json"
        ))
        .unwrap()
        .into_iter()
        .find(|v| v.get("Roster").is_some())
        .unwrap(),
    )
    .unwrap();
    let ServerFrame::Roster(roster) = frame else {
        unreachable!()
    };
    roster.devices[0].clone()
}

#[test]
fn roster_revisions_connections_accounts_and_pages_are_fenced() {
    let ctx = context();
    let you = DeviceKey {
        account_id: ctx.account,
        client_device_id: Uuid::from_u128(7),
    };
    let boot = Uuid::from_u128(8);
    let snapshot = |rev| Roster {
        boot_id: boot,
        rev,
        devices: vec![device(); WINDOW_MAX + 1],
    };
    let mut roster = RosterStore::new(ctx.clone(), you);
    assert!(
        !roster.apply(&ctx, snapshot(1)),
        "a roster is not a welcome"
    );
    assert!(!roster.welcome(
        &ctx,
        DeviceKey {
            account_id: Uuid::nil(),
            ..you
        },
        boot
    ));
    assert!(roster.welcome(&ctx, you, boot));
    assert!(roster.apply(&ctx, snapshot(3)));
    let mut old_connection = ctx.clone();
    old_connection.connection -= 1;
    assert!(!roster.apply(&old_connection, snapshot(99)));
    assert!(!roster.apply(&ctx, snapshot(2)));
    assert!(!roster.apply(&ctx, snapshot(3)));
    let first = roster.page(boot, 3, 0).unwrap();
    assert_eq!(first.devices.len(), WINDOW_MAX);
    assert!(first.has_more);
    let second = roster.page(boot, 3, WINDOW_MAX as u64).unwrap();
    assert_eq!(second.devices.len(), 1);
    assert!(!second.has_more);
    assert!(roster.apply(&ctx, snapshot(4)));
    assert!(
        roster.page(boot, 3, WINDOW_MAX as u64).is_none(),
        "mixed revisions cannot be concatenated"
    );
    let new_boot = Uuid::from_u128(9);
    assert!(!roster.welcome(&ctx, you, new_boot));
    roster.close();
    assert!(roster.page(boot, 4, 0).is_none());
    let ctx = RemoteContext {
        connection: 10,
        ..ctx
    };
    let mut roster = RosterStore::new(ctx.clone(), you);
    assert!(roster.welcome(&ctx, you, new_boot));
    assert!(!roster.apply(&ctx, snapshot(5)));
    assert!(roster.apply(
        &ctx,
        Roster {
            boot_id: new_boot,
            rev: 0,
            devices: vec![]
        }
    ));
}

#[test]
fn stale_native_callbacks_cannot_complete_or_act_on_replacement_playback() {
    let ctx = follow_context();
    let mut driver =
        FollowDriver::new(ctx.clone(), timeline(), 100, Lead::default());
    for stale in [
        FollowContext {
            command: Uuid::nil(),
            ..ctx.clone()
        },
        FollowContext {
            session: SessionId(Uuid::nil()),
            ..ctx.clone()
        },
        FollowContext {
            remote: RemoteContext {
                epoch: 5,
                ..context()
            },
            ..ctx.clone()
        },
    ] {
        assert!(driver.step(&stale, 200, None).is_none());
        assert!(!driver.retarget(&stale, timeline(), 200));
    }
    let initial = driver.step(&ctx, 100, None).unwrap();
    assert!(initial.actions.contains(&Act::Mute));
    assert_eq!(initial.context, ctx);
    assert!(driver.step(&ctx, 99, None).is_none());
    for now in [1_000_000, 10_000_000, 100_000_000] {
        let step = driver.step(&ctx, now, None).unwrap();
        assert!(
            !step.done,
            "elapsed time alone cannot prove native alignment"
        );
        assert!(step.measured.is_none());
    }
    driver.cancel();
    assert!(driver.step(&ctx, 100_000_001, None).is_none());
    assert!(!driver.retarget(&ctx, timeline(), 100_000_001));
}

fn lead(value: &Value) -> Lead {
    Lead {
        start_us: value["start_us"].as_u64().unwrap(),
        seek_us: value["seek_us"].as_u64().unwrap(),
        settle_us: value["settle_us"].as_u64().unwrap(),
        rate_gain_ppm: value["rate_gain_ppm"].as_u64().unwrap(),
        start_measured: value["start_measured"].as_bool().unwrap(),
        seek_measured: value["seek_measured"].as_bool().unwrap(),
        rate_measured: value["rate_measured"].as_bool().unwrap(),
    }
}
fn action(value: &Act) -> Value {
    match *value {
        Act::Mute => json!("Mute"),
        Act::Unmute => json!("Unmute"),
        Act::Play => json!("Play"),
        Act::Pause => json!("Pause"),
        Act::Seek { position_us } => json!({"Seek": position_us}),
        Act::Rate { ppm } => json!({"Rate": ppm}),
        Act::Pace { ppm } => json!({"Pace": ppm}),
        Act::Done { proven } => json!({"Done": proven}),
    }
}

#[test]
fn native_boundary_replays_the_existing_android_and_rust_acquisition_corpus() {
    let fixture: Value = serde_json::from_str(include_str!(
        "../../../fixtures/remote/acquisition-v1.json"
    ))
    .unwrap();
    for (name, scenario) in fixture["scenarios"].as_object().unwrap() {
        let ctx = follow_context();
        let mut driver = FollowDriver::new(
            ctx.clone(),
            serde_json::from_value(scenario["leader"].clone()).unwrap(),
            0,
            lead(&scenario["lead"]),
        );
        let mut last_lead = None;
        for step in scenario["steps"].as_array().unwrap() {
            let now = step["now_us"].as_u64().unwrap();
            if !step["retarget"].is_null() {
                assert!(driver.retarget(
                    &ctx,
                    serde_json::from_value(step["retarget"].clone()).unwrap(),
                    now
                ));
            }
            let s = &step["sample"];
            let sample = (!s.is_null()).then(|| Sample {
                requested_us: s["requested_us"].as_u64().unwrap(),
                server_us: s["server_us"].as_u64().unwrap(),
                position_us: s["position_us"].as_u64().unwrap(),
                rendering: serde_json::from_value(s["rendering"].clone())
                    .unwrap(),
                rate_ppm: s["rate_ppm"].as_i64().unwrap() as i32,
                uncertainty_us: s["uncertainty_us"].as_u64().unwrap(),
            });
            let out = driver.step(&ctx, now, sample).unwrap();
            assert_eq!(
                json!(out.actions.iter().map(action).collect::<Vec<_>>()),
                step["acts"],
                "{name} at {now}"
            );
            last_lead = Some(out.lead);
        }
        assert_eq!(last_lead.unwrap(), lead(&scenario["final_lead"]), "{name}");
    }
}
