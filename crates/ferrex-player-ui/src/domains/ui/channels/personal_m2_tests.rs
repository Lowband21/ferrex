use super::{
    tests::{board, ready},
    *,
};
use ferrex_model::MovieID;
use ferrex_player_api::channels::{PersonalChannelCode, PersonalDelivery};

fn preview(draft: &Draft) -> Preview {
    Preview {
        id: Uuid::new_v4(),
        expires_at: i64::MAX,
        content_hash: "accepted".into(),
        draft_id: draft.id,
        generation: draft.generation,
        initialization: HashMap::new(),
        forecast: ForecastView::default(),
    }
}
fn read_key(effects: &[Effect]) -> ReadKey {
    effects
        .iter()
        .find_map(|effect| match effect {
            Effect::Read { key, .. } => Some(key.clone()),
            _ => None,
        })
        .expect("read effect")
}
fn write_id(effects: &[Effect]) -> Uuid {
    let [Effect::Write { command_id, .. }] = effects else {
        panic!("one immutable write")
    };
    *command_id
}
fn failed(
    state: &mut PersonalState,
    id: Uuid,
    error: PersonalChannelError,
) -> Vec<Effect> {
    update(
        state,
        Message::WriteCompleted {
            authority: state.authority.clone().unwrap(),
            command_id: id,
            result: Err(error),
        },
    )
}
fn changed() -> PersonalChannelError {
    PersonalChannelError {
        code: PersonalChannelCode::PreviewStale,
        delivery: PersonalDelivery::Rejected,
        status: Some(409),

        message: None,
    }
}
fn global(media: MediaID, count: u64, revision: u64) -> GlobalItem {
    GlobalItem {
        media_id: media,
        canonical_key: "tmdb:movie:71".into(),
        watched: count > 0,
        completion_count: count,
        revision,
    }
}
fn copies() -> (PersonalState, MediaID, MediaID) {
    let mut state = ready();
    let first = MediaID::Movie(MovieID(Uuid::from_u128(501)));
    let other = MediaID::Movie(MovieID(Uuid::from_u128(502)));
    state.global.observe(global(first, 2, 1));
    state.global.observe(global(other, 2, 1));
    (state, first, other)
}
fn editing() -> (PersonalState, Uuid) {
    let mut state = ready();
    let channel = Uuid::new_v4();
    let mut current = board(channel, 1);
    current.has_started = true;
    current.status = PlaybackStatus::Paused;
    current.session_revision = 4;
    current.current = Some(TurnView {
        key: "fixed-current".into(),
        source_id: current.sources[0].id,
        source_title: "A series".into(),
        progress: Progress::Independent,
        partial: false,
        items: vec![ItemView {
            media_id: MediaID::Movie(MovieID(Uuid::new_v4())),
            title: "Committed item".into(),
            subtitle: None,
            duration_ms: Some(180_000),
            position_ms: 60_000,
            occurrence_id: Some(Uuid::new_v4()),
        }],
    });
    state.draft = Some(current.edit());
    let draft = state.draft.as_mut().unwrap();
    draft.title = "My retained edits".into();
    state.presentation.route = Route::Sources(draft.id);
    state.presentation.focus = Some(FocusKey::Name(draft.id));
    state.preview = Some(preview(draft));
    state.boards.insert(channel, current);
    (state, channel)
}
#[test]
fn preview_must_finish_before_an_older_programme_can_be_saved() {
    let (mut state, _) = editing();
    assert!(state.save_enabled());
    let refresh = update(&mut state, Message::Refresh);
    assert!(!state.save_enabled());
    assert!(update(&mut state, Message::Save).is_empty());
    update(
        &mut state,
        Message::ReadCompleted {
            key: read_key(&refresh),
            result: Err(PersonalChannelError::protocol(
                PersonalDelivery::ReadOnly,
            )),
        },
    );
    assert!(!state.save_enabled());
    assert!(state.writes.is_empty());
    let retry = update(&mut state, Message::Refresh);
    let fresh = preview(state.draft.as_ref().unwrap());
    let next = fresh.id;
    update(
        &mut state,
        Message::ReadCompleted {
            key: read_key(&retry),
            result: Ok(ReadResponse::Preview(fresh)),
        },
    );
    let save = update(&mut state, Message::Save);
    assert!(
        matches!(&save[..],[Effect::Write{payload:WritePayload::Save{preview,..},..}] if preview.id==next)
    );
}

fn stale_preview(state: &mut PersonalState, channel: Uuid, revision: u64) {
    let key = read_key(&update(state, Message::Refresh));
    let effects = update(
        state,
        Message::ReadCompleted {
            key,
            result: Err(changed()),
        },
    );
    let session = read_key(&effects);
    assert_eq!(session.target, ReadTarget::Session(channel));
    let mut saved = state.boards[&channel].clone();
    saved.definition_revision = revision;
    saved.title = "Currently saved title".into();
    update(
        state,
        Message::ReadCompleted {
            key: session,
            result: Ok(ReadResponse::Board(saved)),
        },
    );
}

#[test]
fn personal_m2_manual_capabilities_alias_lock_and_original_uncertain_retry() {
    let (mut state, first, other) = copies();
    state.limits.as_mut().unwrap().manual_watch = false;
    assert!(update(&mut state, Message::Mark(first, true)).is_empty());
    state.limits.as_mut().unwrap().manual_watch = true;
    let original = write_id(&update(&mut state, Message::Mark(first, true)));
    failed(
        &mut state,
        original,
        PersonalChannelError::protocol(PersonalDelivery::Uncertain),
    );
    assert!(update(&mut state, Message::Mark(other, false)).is_empty());
    assert_eq!(state.pending_manual(other).unwrap().command_id, original);
    state.limits.as_mut().unwrap().manual_watch = false;
    let retry = update(&mut state, Message::RetryWrite(original));
    assert_eq!(write_id(&retry), original);
    failed(&mut state, original, changed());
    assert_eq!(state.writes[&original].phase, WritePhase::Uncertain);
    assert!(matches!(&state.writes[&original].payload,
        WritePayload::Manual { media_id, expected_revision: 1, canonical_key, action: ManualAction::Watched }
        if *media_id == first && canonical_key == "tmdb:movie:71"));
}

#[test]
fn personal_m2_undo_from_an_alias_targets_original_receipt_and_clears_both_copies()
 {
    let (mut state, first, other) = copies();
    let action = write_id(&update(&mut state, Message::Mark(first, true)));
    let receipt = Uuid::new_v4();
    let authority = state.authority.clone().unwrap();
    update(
        &mut state,
        Message::WriteCompleted {
            authority: authority.clone(),
            command_id: action,
            result: Ok(WriteResponse::Manual {
                media_id: first,
                action_id: receipt,
                items: vec![global(first, 3, 2)],
                undoable: true,
            }),
        },
    );
    assert_eq!(state.global.get(&other).unwrap().completion_count, 3);
    assert_eq!(state.manual_receipt(other), Some((first, receipt)));
    state.limits.as_mut().unwrap().undo = false;
    assert!(update(&mut state, Message::Undo(other)).is_empty());
    state.limits.as_mut().unwrap().undo = true;
    let undo = write_id(&update(&mut state, Message::Undo(other)));
    assert!(matches!(&state.writes[&undo].payload,
        WritePayload::Manual { media_id, action: ManualAction::Undo { action_id }, .. }
        if *media_id == first && *action_id == receipt));
    assert!(update(&mut state, Message::Mark(other, false)).is_empty());
    update(
        &mut state,
        Message::WriteCompleted {
            authority,
            command_id: undo,
            result: Ok(WriteResponse::Manual {
                media_id: first,
                action_id: Uuid::new_v4(),
                items: vec![global(first, 2, 3)],
                undoable: false,
            }),
        },
    );
    assert!(state.manual_receipt(first).is_none());
    assert!(state.manual_receipt(other).is_none());
    assert_eq!(state.global.get(&other).unwrap().completion_count, 2);
}

#[test]
fn personal_m2_wrong_canonical_ack_cannot_settle_a_manual_action() {
    let (mut state, first, _) = copies();
    let action = write_id(&update(&mut state, Message::Mark(first, true)));
    let mut wrong = global(first, 99, 3);
    wrong.canonical_key = "different identity".into();
    let authority = state.authority.clone().unwrap();
    update(
        &mut state,
        Message::WriteCompleted {
            authority,
            command_id: action,
            result: Ok(WriteResponse::Manual {
                media_id: first,
                action_id: Uuid::new_v4(),
                items: vec![wrong],
                undoable: true,
            }),
        },
    );
    assert_eq!(state.writes[&action].phase, WritePhase::Uncertain);
    assert_eq!(state.global.get(&first).unwrap().completion_count, 2);
    assert!(state.manual_receipt(first).is_none());
}

#[test]
fn personal_m2_detail_watch_reads_are_scoped_without_navigation_or_playback() {
    let (mut state, first, other) = copies();
    state.visible = false;
    let route = state.presentation.route.clone();
    let old = read_key(&update(&mut state, Message::WatchContext(Some(first))));
    let current =
        read_key(&update(&mut state, Message::WatchContext(Some(other))));
    let limits = state.limits.clone();
    update(
        &mut state,
        Message::ReadCompleted {
            key: old,
            result: Ok(ReadResponse::WatchContext {
                limits: limits.clone(),
                items: vec![global(first, 99, 9)],
            }),
        },
    );
    assert_eq!(state.global.get(&first).unwrap().completion_count, 2);
    update(
        &mut state,
        Message::ReadCompleted {
            key: current.clone(),
            result: Ok(ReadResponse::WatchContext {
                limits,
                items: vec![global(other, 3, 2)],
            }),
        },
    );
    update(&mut state, Message::WatchContext(None));
    update(
        &mut state,
        Message::ReadCompleted {
            key: current,
            result: Ok(ReadResponse::Watch(vec![global(other, 88, 8)])),
        },
    );
    assert_eq!(state.global.get(&first).unwrap().completion_count, 3);
    assert_eq!(state.presentation.route, route);
    assert!(state.playback_pending.is_none());
}

#[test]
fn personal_m2_definition_reload_keeps_edits_focus_and_requires_explicit_review()
 {
    let (mut state, channel) = editing();
    let original = state.draft.clone().unwrap();
    let focus = state.presentation.focus.clone();
    stale_preview(&mut state, channel, 2);
    let draft = state.draft.as_ref().unwrap();
    assert_eq!(draft.id, original.id);
    assert_eq!(draft.generation, original.generation);
    assert_eq!(draft.editing, Some((channel, 1)));
    assert_eq!(draft.title, original.title);
    assert_eq!(state.presentation.focus, focus);
    assert_eq!(
        state.boards[&channel].current.as_ref().unwrap().items[0].position_ms,
        60_000
    );
    assert!(!state.save_enabled());
    let next = update(&mut state, Message::PreviewMyChanges);
    let Effect::Read {
        request: ReadRequest::Preview(next_draft),
        ..
    } = next.first().unwrap()
    else {
        panic!("fresh preview only")
    };
    assert_eq!(next_draft.id, original.id);
    assert_eq!(next_draft.title, original.title);
    assert_eq!(next_draft.editing, Some((channel, 2)));
    assert_ne!(next_draft.generation, original.generation);
    assert!(state.writes.is_empty());
    let fresh = preview(next_draft);
    update(
        &mut state,
        Message::ReadCompleted {
            key: read_key(&next),
            result: Ok(ReadResponse::Preview(fresh)),
        },
    );
    assert!(state.save_enabled());
}

#[test]
fn personal_m2_using_saved_settings_is_explicit_and_keeps_the_draft_identity() {
    let (mut state, channel) = editing();
    let id = state.draft.as_ref().unwrap().id;
    stale_preview(&mut state, channel, 3);
    let effects = update(&mut state, Message::UseSavedSettings);
    assert!(matches!(
        effects.as_slice(),
        [Effect::Read {
            request: ReadRequest::Preview(_),
            ..
        }]
    ));
    let draft = state.draft.as_ref().unwrap();
    assert_eq!(draft.id, id);
    assert_eq!(draft.title, "Currently saved title");
    assert_eq!(draft.editing, Some((channel, 3)));
    assert!(state.writes.is_empty());
}

#[test]
fn personal_m2_rejected_retry_cannot_replace_an_uncertain_save_during_review() {
    let (mut state, channel) = editing();
    let original_draft = state.draft.clone().unwrap();
    let original_preview = state.preview.clone().unwrap();
    let command = write_id(&update(&mut state, Message::Save));
    failed(
        &mut state,
        command,
        PersonalChannelError::protocol(PersonalDelivery::Uncertain),
    );
    let key = read_key(&failed(&mut state, command, changed()));
    let mut saved = state.boards[&channel].clone();
    saved.definition_revision = 2;
    update(
        &mut state,
        Message::ReadCompleted {
            key,
            result: Ok(ReadResponse::Board(saved)),
        },
    );
    assert!(update(&mut state, Message::PreviewMyChanges).is_empty());
    assert!(update(&mut state, Message::UseSavedSettings).is_empty());
    assert_eq!(
        state.draft.as_ref().unwrap().editing,
        original_draft.editing
    );
    let retry = update(&mut state, Message::RetryWrite(command));
    assert_eq!(write_id(&retry), command);
    let WritePayload::Save { draft, preview } = &state.writes[&command].payload
    else {
        panic!("original save")
    };
    assert_eq!(draft.generation, original_draft.generation);
    assert_eq!(draft.editing, original_draft.editing);
    assert_eq!(preview.id, original_preview.id);
    assert_eq!(state.writes.len(), 1);
    assert!(!state.save_enabled());
}

#[test]
fn personal_m2_expired_preview_with_unchanged_definition_only_refreshes_preview()
 {
    let (mut state, channel) = editing();
    let before = state.draft.clone().unwrap();
    stale_preview(&mut state, channel, 1);
    assert!(state.definition_review.is_none());
    assert!(state.reads.in_flight(&ReadTarget::Preview(before.id)));
    assert_eq!(state.draft.as_ref().unwrap().generation, before.generation);
    assert_eq!(state.draft.as_ref().unwrap().title, before.title);
    assert!(state.writes.is_empty());
}

#[test]
fn a_long_name_cannot_start_a_preview_until_the_trimmed_title_fits() {
    let (mut state, _) = editing();
    let name = "🍿".repeat(50);
    update(&mut state, Message::NameChanged(format!(" {name}  ")));
    let limits = state.limits.as_ref().unwrap();
    assert!(state.draft.as_ref().unwrap().validate(limits).is_ok());
    let effects = update(&mut state, Message::NameChanged(format!("{name}a")));
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, Effect::Read { .. }))
    );
    let draft = state.draft.as_ref().unwrap();
    assert_eq!(
        draft.validate(state.limits.as_ref().unwrap()),
        Err(DraftIssue::NameTooLong)
    );
    assert!(state.writes.is_empty());
}

#[test]
fn personal_m2_empty_update_requires_server_acceptance_and_keeps_the_committed_turn()
 {
    let (mut state, channel) = editing();
    let source = state.draft.as_ref().unwrap().sources[0].id;
    let effects = update(&mut state, Message::RemoveSource(source));
    let empty = state.draft.clone().unwrap();
    assert!(empty.sources.is_empty());
    assert!(empty.validate(state.limits.as_ref().unwrap()).is_ok());
    let mut new = empty.clone();
    new.editing = None;
    assert_eq!(
        new.validate(state.limits.as_ref().unwrap()),
        Err(DraftIssue::Sources)
    );
    assert!(update(&mut state, Message::Save).is_empty());
    update(
        &mut state,
        Message::ReadCompleted {
            key: read_key(&effects),
            result: Ok(ReadResponse::Preview(preview(&empty))),
        },
    );
    let rejected = write_id(&update(&mut state, Message::Save));
    failed(
        &mut state,
        rejected,
        PersonalChannelError::from_server_code(
            "channel_personal_definition_invalid",
            400,
            true,
            true,
        ),
    );
    assert!(
        matches!(state.presentation.route, Route::Sources(id) if id == empty.id)
    );
    assert_eq!(state.boards[&channel].sources.len(), 1);
    assert!(state.draft.as_ref().unwrap().sources.is_empty());
    let accepted = write_id(&update(&mut state, Message::Save));
    let mut saved = state.boards[&channel].clone();
    saved.definition_revision = 2;
    saved.sources.clear();
    saved.current = None;
    let authority = state.authority.clone().unwrap();
    let effects = update(
        &mut state,
        Message::WriteCompleted {
            authority,
            command_id: accepted,
            result: Ok(WriteResponse::Saved { board: saved }),
        },
    );
    assert!(state.boards[&channel].sources.is_empty());
    assert_eq!(
        state.boards[&channel].current.as_ref().unwrap().items[0].position_ms,
        60_000
    );
    assert_eq!(state.boards[&channel].source_order, empty.source_order);
    assert_eq!(state.presentation.route, Route::Board(channel));
    assert!(
        !effects
            .iter()
            .any(|effect| matches!(effect, Effect::Playback { .. }))
    );
}

#[test]
fn personal_m2_review_fix_stale_watch_revision_requires_read_before_new_action()
{
    let (mut state, first, _) = copies();
    state.presentation.route = Route::WatchRecord(first);
    let rejected = write_id(&update(&mut state, Message::Mark(first, true)));
    failed(
        &mut state,
        rejected,
        PersonalChannelError::from_server_code(
            "watch_revision_changed",
            409,
            true,
            true,
        ),
    );
    assert!(state.manual_needs_refresh(first));
    assert!(update(&mut state, Message::Mark(first, true)).is_empty());
    let key = read_key(&update(&mut state, Message::RefreshWatch(first)));
    assert_eq!(key.target, ReadTarget::Watch(first));
    update(
        &mut state,
        Message::ReadCompleted {
            key,
            result: Ok(ReadResponse::Watch(vec![global(first, 4, 3)])),
        },
    );
    assert!(!state.manual_needs_refresh(first));
    let fresh = write_id(&update(&mut state, Message::Mark(first, true)));
    assert_ne!(fresh, rejected);
    assert!(matches!(
        state.writes[&fresh].payload,
        WritePayload::Manual {
            expected_revision: 3,
            ..
        }
    ));
    assert!(matches!(
        state.writes[&rejected].payload,
        WritePayload::Manual {
            expected_revision: 1,
            ..
        }
    ));
    assert_eq!(state.writes[&rejected].phase, WritePhase::Rejected);
}

#[test]
fn personal_m2_review_fix_retained_editor_review_does_not_hijack_other_route_refresh()
 {
    let (mut state, original) = editing();
    stale_preview(&mut state, original, 2);
    assert!(state.definition_review.is_some());
    let other = Uuid::new_v4();
    state.boards.insert(other, board(other, 1));
    state.presentation.route = Route::Board(other);
    let effects = update(&mut state, Message::Refresh);
    assert!(effects.iter().any(|effect| matches!(effect, Effect::Read { key, .. } if key.target == ReadTarget::Session(other))));
    assert!(!effects.iter().any(|effect| matches!(effect, Effect::Read { key, .. } if key.target == ReadTarget::Session(original))));
    state.presentation.route = Route::Directory;
    assert_eq!(
        read_key(&update(&mut state, Message::Refresh)).target,
        ReadTarget::Directory
    );
    let first = MediaID::Movie(MovieID(Uuid::new_v4()));
    state.presentation.route = Route::WatchRecord(first);
    assert_eq!(
        read_key(&update(&mut state, Message::Refresh)).target,
        ReadTarget::Watch(first)
    );
    assert_eq!(state.draft.as_ref().unwrap().editing, Some((original, 1)));
    assert!(state.definition_review.is_some());
}
