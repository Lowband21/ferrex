//! Decode actual server envelopes. Derive later receipts by advancing only
//! the fields an acknowledged observation is allowed to change.
use super::*;
use crate::channels::{
    ChannelCard, ChannelControl, ChannelKind, ChannelModeView,
    ChannelPlaybackCommand, ChannelSample, ChannelTune,
};
use serde_json::{Value, json};

fn fixture(personal: bool) -> Value {
    let raw = if personal {
        include_str!(
            "../../../../../ferrex-server/tests/fixtures/channels/personal-needs-attention.json"
        )
    } else {
        include_str!(
            "../../../../../ferrex-server/tests/fixtures/channels/finite-current.json"
        )
    };
    serde_json::from_str::<Value>(raw).unwrap()["data"].clone()
}

fn setup(personal: bool) -> (ChannelCard, ChannelModeView) {
    let client = client();
    let mut view = client
        .decode_session(
            &Uuid::from_u128(1).to_string(),
            200,
            None,
            &bytes(&fixture(personal)["session"]),
        )
        .unwrap();
    view.revision -= 1;
    let card = ChannelCard {
        id: view.channel_id.clone(),
        revision: view.definition_revision,
        title: "Evenings".into(),
        kind: view.kind,
        archived: false,
        unavailable: false,
        count: 3,
        following: false,
    };
    let mode = ChannelModeView {
        revision: 4,
        generation: 1,
        active: None,
        on_this_device: false,
        sessions: vec![view],
    };
    (card, mode)
}

fn tune(personal: bool) -> ChannelPlaybackCommand {
    let (card, mode) = setup(personal);
    client()
        .tune(
            &Uuid::from_u128(8).to_string(),
            &Uuid::from_u128(2).to_string(),
            &card,
            &mode,
            ChannelTune::Resume,
        )
        .unwrap()
}

fn sample(sequence: u64) -> ChannelSample {
    ChannelSample {
        engine: 1,
        sequence,
        position_ms: sequence * 1000,
        duration_ms: Some(600_000),
    }
}

fn playing(personal: bool) -> Value {
    let mut r = fixture(personal);
    if personal {
        r["session"]["session"]["status"] = json!("playing");
        let row = &mut r["session"]["session"]["current_turn"]["items"][1];
        row["notice"] = Value::Null;
        row["title"] = json!("Episode 2");
        r["directive"] = json!({"kind":"personal","ticket":r["session"]["session"]["ticket"]});
    }
    r
}

#[test]
fn a_ticket_in_a_read_or_attention_response_cannot_launch() {
    let r = fixture(true);
    let programme = client()
        .decode_session_programme(
            &Uuid::from_u128(1).to_string(),
            200,
            None,
            &bytes(&r["session"]),
        )
        .unwrap();
    assert_eq!(programme.offset, 1);
    assert!(programme.current.is_none());
    assert!(programme.incomplete);
    assert_eq!(programme.remaining[0].title, "Episode 3");
    let playback = tune(true).decode(200, None, &bytes(&r)).unwrap();
    assert!(playback.view().load.is_none());
    assert!(
        playback
            .control(
                &id(9).to_string(),
                ChannelControl::Checkpoint,
                Some(sample(1))
            )
            .is_err()
    );
}

#[test]
fn failed_load_can_only_be_skipped_on_the_same_selected_device_and_session() {
    let operation = id(82).to_string();
    for personal in [true, false] {
        let mut r = fixture(personal);
        let device = r["mode"]["device_id"].as_str().unwrap().to_owned();
        r["session"]["session"]["status"] = json!("needs_attention");
        let (card, mut mode) = setup(personal);
        let (programme, skip) = client()
            .decode_guide_session(&card.id, 200, None, &bytes(&r["session"]))
            .unwrap();
        let skip = skip.unwrap();
        mode.revision = 5;
        mode.generation = 2;
        mode.sessions = vec![programme.session.clone()];
        mode.active = Some(card.id.clone());
        assert!(skip.actions(&mode).is_empty());
        mode.on_this_device = true;
        let action = ChannelTune::SkipTitle;
        assert!(skip.actions(&mode).contains(&action));
        // Normal tune cannot authorize a skip without the bound selection.
        assert!(
            client()
                .tune(&operation, &device, &card, &mode, action)
                .is_err()
        );
        assert!(
            skip.prepare(
                &grant(),
                &operation,
                &device,
                &card,
                &mode,
                ChannelTune::Resume
            )
            .is_err()
        );
        let mut stale = mode.clone();
        stale.generation += 1;
        assert!(skip.actions(&stale).is_empty());
        stale = mode.clone();
        stale.sessions[0].revision += 1;
        assert!(
            skip.prepare(&grant(), &operation, &device, &card, &stale, action)
                .is_err()
        );
        let mut other = grant();
        other.policy_revision += 1;
        assert!(
            skip.prepare(&other, &operation, &device, &card, &mode, action)
                .is_err()
        );
        let command = skip
            .prepare(&grant(), &operation, &device, &card, &mode, action)
            .unwrap();
        let sent: Value = serde_json::from_slice(
            &command.request(&grant()).unwrap().body.unwrap(),
        )
        .unwrap();
        assert_eq!(
            sent["command"]["ticket"],
            r["session"]["session"]["ticket"]
        );
        assert!(sent["command"]["observation"].is_null());
        assert_eq!(sent["expected_mode_revision"], 5);
        assert_eq!(sent["expected_session_revision"], 4);
        if personal {
            assert_eq!(sent["command"]["kind"], "next_item");
            let turn = skip
                .prepare(
                    &grant(),
                    &id(83).to_string(),
                    &device,
                    &card,
                    &mode,
                    ChannelTune::SkipTurn,
                )
                .unwrap();
            let second: Value = serde_json::from_slice(
                &turn.request(&grant()).unwrap().body.unwrap(),
            )
            .unwrap();
            assert_eq!(second["command"]["ticket"], sent["command"]["ticket"]);
            assert_eq!(second["command"]["kind"], "skip_turn");
            assert!(second["command"]["observation"].is_null());
            let mut older = caps();
            older.item_navigation_version = None;
            let old = ChannelClient::decode(grant(), 200, None, &bytes(&older))
                .unwrap();
            let (_, alternate) = old
                .decode_guide_session(
                    &card.id,
                    200,
                    None,
                    &bytes(&r["session"]),
                )
                .unwrap();
            assert_eq!(
                alternate.unwrap().actions(&mode),
                vec![ChannelTune::SkipTurn]
            );
            r["session"]["session"]["item_replay"] = json!(true);
            let replay = client()
                .decode_guide_session(
                    &card.id,
                    200,
                    None,
                    &bytes(&r["session"]),
                )
                .unwrap()
                .1
                .unwrap();
            assert_eq!(replay.actions(&mode), vec![ChannelTune::SkipTitle]);
            assert!(
                replay
                    .prepare(
                        &grant(),
                        &operation,
                        &device,
                        &card,
                        &mode,
                        ChannelTune::SkipTurn
                    )
                    .is_err()
            );
            assert!(
                old.decode_guide_session(
                    &card.id,
                    200,
                    None,
                    &bytes(&r["session"])
                )
                .unwrap()
                .1
                .is_none()
            );
        } else {
            assert_eq!(sent["command"]["kind"], "advance");
            assert!(
                skip.prepare(
                    &grant(),
                    &operation,
                    &device,
                    &card,
                    &mode,
                    ChannelTune::SkipTurn
                )
                .is_err()
            );
            assert_eq!(sent["command"]["reason"], "user_skip");
        }
        r["session"]["session"]["ticket"]["lease_epoch"] = json!(1);
        assert!(
            client()
                .decode_guide_session(
                    &card.id,
                    200,
                    None,
                    &bytes(&r["session"])
                )
                .unwrap()
                .1
                .is_none()
        );
        let playing = playing(personal);
        assert!(
            client()
                .decode_guide_session(
                    &card.id,
                    200,
                    None,
                    &bytes(&playing["session"])
                )
                .unwrap()
                .1
                .is_none()
        );
        assert!(command.decode(200, None, &bytes(&playing)).is_err());

        // A fresh delivery for the following occurrence must pass the same
        // checks as in-player navigation, including the personal binding.
        let mut reply = playing;
        reply["mode"]["revision"] = json!(6);
        reply["mode"]["generation"] = json!(3);
        reply["receipt"]["mode_revision"] = json!(6);
        reply["receipt"]["session_revision"] = json!(5);
        reply["receipt"]["command_id"] = json!(operation);
        let mut ticket = reply["directive"]["ticket"].clone();
        ticket["server_generation"] = json!(3);
        ticket["directive_id"] = json!(id(84));
        let run = &mut reply["session"]["session"];
        run["revision"] = json!(5);
        let next = if personal {
            run["item_index"] = json!(2);
            let entry = &run["current_turn"]["items"][2];
            ticket["viewing_binding"]["viewing_id"] =
                entry["viewing_id"].clone();
            ticket["viewing_binding"]["canonical_media_key"] =
                entry["canonical_media_key"].clone();
            entry
        } else {
            run["cursor"] = json!(2);
            &run["lineup"]["entries"][2]
        };
        ticket["occurrence_id"] = next["occurrence_id"].clone();
        ticket["media_id"] = next["media_id"].clone();
        run["ticket"] = ticket.clone();
        reply["directive"]["ticket"] = ticket;
        let next = command.decode(200, None, &bytes(&reply)).unwrap().view();
        assert_eq!(next.session.current_title.as_deref(), Some("Episode 3"));
        assert!(next.load.is_some());
        assert_eq!(next.load, next.session.item);
        reply["mode"]["device_id"] = json!(id(42));
        assert!(command.decode(200, None, &bytes(&reply)).is_err());
    }
}

#[test]
fn only_the_acknowledged_device_and_exact_occurrence_can_play() {
    for p in [false, true] {
        let command = tune(p);
        let answer = playing(p);
        assert!(
            command
                .decode(200, None, &bytes(&answer))
                .unwrap()
                .view()
                .load
                .is_some()
        );
        for key in [
            "/receipt/command_id",
            "/mode/device_id",
            "/mode/active_channel_id",
            "/directive/ticket/occurrence_id",
            "/directive/ticket/directive_id",
        ] {
            let mut wrong = answer.clone();
            *wrong.pointer_mut(key).unwrap() = json!(id(99));
            assert!(
                command.decode(200, None, &bytes(&wrong)).is_err(),
                "{key}"
            );
        }
        let mut changed = answer.clone();
        changed["receipt"]["directive_current"] = json!(false);
        assert!(command.decode(200, None, &bytes(&changed)).is_err());
        let mut changed = answer;
        changed["mode"]["generation"] = json!(33);
        assert!(command.decode(200, None, &bytes(&changed)).is_err());
    }
}

#[test]
fn checkpoint_continues_one_ticket_and_never_manufactures_an_end() {
    for p in [false, true] {
        let command = tune(p);
        let mut answer = playing(p);
        let playback = command.decode(200, None, &bytes(&answer)).unwrap();
        let operation = id(9).to_string();
        let checkpoint = playback
            .control(&operation, ChannelControl::Checkpoint, Some(sample(1)))
            .unwrap();
        let request = checkpoint.request(&grant()).unwrap();
        assert!(!request.read_only);
        assert_eq!(request, checkpoint.request(&grant()).unwrap());
        let mut changed = grant();
        changed.policy_revision += 1;
        assert!(checkpoint.request(&changed).is_err());
        let value: Value =
            serde_json::from_slice(request.body.as_ref().unwrap()).unwrap();
        assert_eq!(
            value["command"]["observation"]["ticket"],
            answer["directive"]["ticket"]
        );
        answer["receipt"]["command_id"] = json!(operation);
        answer["receipt"]["mode_revision"] = json!(6);
        answer["receipt"]["session_revision"] = json!(5);
        answer["mode"]["revision"] = json!(6);
        answer["session"]["session"]["revision"] = json!(5);
        answer["session"]["session"]["position_ms"] = json!(1000);
        assert!(checkpoint.decode(200, None, &bytes(&answer)).is_err());
        answer["directive"] = Value::Null;
        let running = checkpoint.decode(200, None, &bytes(&answer)).unwrap();
        assert!(running.view().load.is_none());
        assert!(
            running
                .control(&id(10).to_string(), ChannelControl::Ended, None)
                .is_err()
        );
        assert!(
            running
                .control(
                    &id(10).to_string(),
                    ChannelControl::Ended,
                    Some(sample(1))
                )
                .is_err()
        );
        let failure = running
            .control(&id(11).to_string(), ChannelControl::LoadFailed, None)
            .unwrap()
            .request(&grant())
            .unwrap();
        let failed: Value =
            serde_json::from_slice(failure.body.as_ref().unwrap()).unwrap();
        assert_eq!(failed["command"]["kind"], "load_failed");
        assert_eq!(
            failed["command"]["ticket"],
            value["command"]["observation"]["ticket"]
        );
        assert!(failed["command"].get("observation").is_none());
        assert!(
            running
                .control(
                    &id(11).to_string(),
                    ChannelControl::LoadFailed,
                    Some(sample(2))
                )
                .is_err()
        );

        let eof = running
            .control(
                &id(10).to_string(),
                ChannelControl::Ended,
                Some(sample(2)),
            )
            .unwrap();
        let request = eof.request(&grant()).unwrap();
        let value: Value =
            serde_json::from_slice(request.body.as_ref().unwrap()).unwrap();
        assert_eq!(value["expected_mode_revision"], 6);
        assert_eq!(value["expected_session_revision"], 5);
        assert_eq!(value["command"]["reason"], "eof");
        assert_eq!(
            value["command"]["kind"],
            if p { "complete_item" } else { "advance" }
        );
    }
}

#[test]
fn player_lineup_keeps_actual_order_hides_revoked_rows_and_drops_expired_previews()
 {
    for personal in [false, true] {
        let mut answer = playing(personal);
        if personal {
            let row =
                &mut answer["session"]["session"]["current_turn"]["items"][2];
            row["notice"] =
                json!({"code": "hidden", "message": "Access changed"});
        }
        let active = tune(personal).decode(200, None, &bytes(&answer)).unwrap();
        let mut changed = grant();
        changed.policy_revision += 1;
        assert!(active.lineup(&changed).is_err());
        let lineup = active.lineup(&grant()).unwrap().unwrap();
        assert!(!lineup.replaying);
        assert_eq!(lineup.cursor, 1);
        assert_eq!(lineup.entries.len(), 3);
        assert_eq!(lineup.entries[0].as_ref().unwrap().title, "Episode 1");
        assert_eq!(lineup.entries[1].as_ref().unwrap().title, "Episode 2");
        assert_eq!(lineup.entries[2].is_none(), personal);
        assert!(lineup.forecast.is_none());
    }
}

#[test]
fn navigation_cannot_reveal_a_title_withdrawn_in_another_copy_of_the_occurrence()
 {
    for neighbor in [false, true] {
        let mut answer = playing(true);
        let s = &mut answer["session"]["session"];
        s["previous_item"] = s["current_turn"]["items"][0].clone();
        let hidden = if neighbor {
            &mut s["previous_item"]
        } else {
            &mut s["current_turn"]["items"][0]
        };
        hidden["notice"] = json!({"code":"hidden","message":"Unavailable"});
        let active = tune(true).decode(200, None, &bytes(&answer)).unwrap();
        assert!(!active.view().can_previous);
        assert!(active.lineup(&grant()).unwrap().unwrap().entries[0].is_none());
    }
    let mut answer = playing(true);
    let s = &mut answer["session"]["session"];
    s["next_item"] = s["current_turn"]["items"][1].clone();
    s["next_item"]["notice"] = json!({"code":"hidden","message":"Unavailable"});
    assert!(tune(true).decode(200, None, &bytes(&answer)).is_err());
}

#[test]
fn item_navigation_catches_up_from_replays_without_skipping_the_scheduler() {
    let mut answer = playing(true);
    let session = &mut answer["session"]["session"];
    let items = session["current_turn"]["items"].as_array().unwrap().clone();
    session["next_item"] = items[2].clone();
    let regular = tune(true).decode(200, None, &bytes(&answer)).unwrap();
    assert!(regular.view().can_next && regular.view().can_skip_turn);

    // Replay delivery has its own one-item turn and may have a forward
    // history entry. The same control works at the end of the history.
    let session = &mut answer["session"]["session"];
    session["current_turn"]["items"] = json!([items[1]]);
    session["item_index"] = json!(0);
    session["next_item"] = Value::Null;
    let single = tune(true).decode(200, None, &bytes(&answer)).unwrap();
    assert!(single.view().can_next && single.view().can_skip_turn);

    for target in [items[2].clone(), Value::Null] {
        // An older response can still identify the replay by the
        // successor. The last delivery needs the explicit server flag.
        answer["session"]["session"]["item_replay"] = json!(target.is_null());
        answer["session"]["session"]["next_item"] = target;
        let replay = tune(true).decode(200, None, &bytes(&answer)).unwrap();
        let lineup = replay.lineup(&grant()).unwrap().unwrap();
        assert!(lineup.replaying);
        let returning = !answer["session"]["session"]["next_item"].is_null();
        let guide = client()
            .decode_session_programme(
                &replay.view().session.channel_id,
                200,
                None,
                &bytes(&answer["session"]),
            )
            .unwrap();
        assert_eq!(
            guide.remaining.first(),
            lineup.entries.get(1).and_then(Option::as_ref)
        );
        assert_eq!(lineup.cursor, 0);
        assert_eq!(lineup.entries.len(), if returning { 2 } else { 1 });
        if returning {
            assert_eq!(lineup.entries[1].as_ref().unwrap().title, "Episode 3");
        }
        assert!(replay.view().can_next);
        assert!(!replay.view().can_skip_turn);
        let command = replay
            .control(&id(11).to_string(), ChannelControl::Next, Some(sample(1)))
            .unwrap();
        let body = command.request(&grant()).unwrap().body.unwrap();
        let sent: Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(sent["command"]["kind"], "next_item");
        assert_eq!(
            sent["command"]["ticket"],
            answer["session"]["session"]["ticket"]
        );
        assert!(
            replay
                .control(
                    &id(11).to_string(),
                    ChannelControl::SkipTurn,
                    Some(sample(1))
                )
                .is_err()
        );
    }
}

#[test]
fn takeover_is_explicit_and_required_occurrences_survive_reordering() {
    let c = client();
    let (card, mut mode) = setup(false);
    assert_eq!(card.kind, ChannelKind::Finite);
    mode.active = Some(card.id.clone());
    let tune = |a| {
        c.tune(
            &Uuid::from_u128(8).to_string(),
            &Uuid::from_u128(2).to_string(),
            &card,
            &mode,
            a,
        )
    };
    assert!(tune(ChannelTune::Resume).is_err());
    assert!(tune(ChannelTune::Exit).is_err());
    assert!(tune(ChannelTune::TakeOver).is_ok());
    let claim = tune(ChannelTune::AcquireIdle).unwrap();
    let body = claim.request(&grant()).unwrap().body.unwrap();
    let wire: Value = serde_json::from_slice(&body).unwrap();
    assert_eq!(wire["command"]["kind"], "acquire_idle");
    assert_eq!(wire["command"]["channel_id"], card.id);
    mode.on_this_device = true;
    let mut r = fixture(false);
    r["session"]["session"]["revision"] = json!(3);
    r["session"]["session"]["lineup"]["entries"][2]["locked"] = json!(true);
    let programme = c
        .decode_session_programme(&card.id, 200, None, &bytes(&r["session"]))
        .unwrap();
    let apply = |values: &[String]| {
        c.edit_upcoming(
            &id(9).to_string(),
            &Uuid::from_u128(2).to_string(),
            &card,
            &mode,
            &programme,
            values,
        )
    };
    let key = &programme.remaining[0].key;
    assert!(apply(&[]).is_err());
    assert!(apply(&[key.clone(), key.clone()]).is_err());
    assert!(
        apply(&[programme.current.as_ref().unwrap().key.clone(), key.clone()])
            .is_err()
    );
    assert!(apply(std::slice::from_ref(key)).is_ok());

    // It is fine to finish after the current title. Before first play,
    // there must still be a first title to tune into.
    let mut unlocked = programme.clone();
    unlocked.remaining[0].locked = false;
    let clear = |value: &crate::channels::ChannelSessionProgramme| {
        c.edit_upcoming(
            &id(9).to_string(),
            &Uuid::from_u128(2).to_string(),
            &card,
            &mode,
            value,
            &[],
        )
    };
    assert!(clear(&unlocked).is_ok());
    unlocked.can_move_first = true;
    unlocked.current.as_mut().unwrap().locked = false;
    assert!(clear(&unlocked).is_err());
}

#[test]
fn retained_resume_rolls_the_ticket_without_loading_or_advancing() {
    for p in [false, true] {
        let mut answer = playing(p);
        let playback = tune(p).decode(200, None, &bytes(&answer)).unwrap();
        let pause = playback
            .control(
                &id(11).to_string(),
                ChannelControl::Pause,
                Some(sample(1)),
            )
            .unwrap();
        let mut directive = answer["directive"].take();
        answer["session"]["session"]["position_ms"] = json!(1000);
        answer["session"]["session"]["status"] = json!("paused");
        answer["session"]["session"]["revision"] = json!(5);
        answer["mode"]["revision"] = json!(6);
        answer["receipt"]["mode_revision"] = json!(6);
        answer["receipt"]["session_revision"] = json!(5);
        answer["receipt"]["command_id"] = json!(id(11));
        if p {
            answer["session"]["session"]["ticket"] = Value::Null;
            answer["mode"]["generation"] = json!(3);
            let mut wrong = answer.clone();
            wrong["session"]["session"]["current_turn"]["items"][1]["viewing_id"] =
                json!(id(33));
            assert!(pause.decode(200, None, &bytes(&wrong)).is_err());
        }
        let paused = pause.decode(200, None, &bytes(&answer)).unwrap();
        assert!(paused.view().load.is_none());
        // Its answer was lost, and the same command finds it done.
        let mut again = answer.clone();
        again["receipt"]["replayed"] = json!(true);
        again["receipt"]["directive_current"] = json!(!p);
        let repeated = pause.decode(200, None, &bytes(&again)).unwrap();
        assert_eq!(repeated.view(), paused.view());
        again["mode"]["revision"] = json!(7);
        assert!(pause.decode(200, None, &bytes(&again)).is_err());
        again["session"] = Value::Null;
        assert!(pause.decode(200, None, &bytes(&again)).is_err());
        let resume = paused
            .control(&id(12).to_string(), ChannelControl::Resume, None)
            .unwrap();
        let generation = if p { 4 } else { 3 };
        directive["ticket"]["directive_id"] = json!(id(34));
        directive["ticket"]["server_generation"] = json!(generation);
        directive["ticket"]["resume_position_ms"] = json!(1000);
        answer["session"]["session"]["ticket"] = directive["ticket"].clone();
        answer["directive"] = directive;
        answer["session"]["session"]["status"] = json!("playing");
        answer["session"]["session"]["revision"] = json!(6);
        answer["mode"]["generation"] = json!(generation);
        answer["mode"]["revision"] = json!(7);
        answer["receipt"]["mode_revision"] = json!(7);
        answer["receipt"]["session_revision"] = json!(6);
        answer["receipt"]["command_id"] = json!(id(12));
        let continuing = resume.decode(200, None, &bytes(&answer)).unwrap();
        assert!(continuing.view().load.is_none());
        let exit = continuing
            .control(&id(13).to_string(), ChannelControl::Exit, Some(sample(2)))
            .unwrap();
        let request = exit.request(&grant()).unwrap().body.unwrap();
        let value: Value = serde_json::from_slice(&request).unwrap();
        assert_eq!(
            value["command"]["observation"]["ticket"],
            answer["directive"]["ticket"]
        );
    }
}
