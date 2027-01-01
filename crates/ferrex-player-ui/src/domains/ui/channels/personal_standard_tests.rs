use super::{
    tests::{board, ready},
    *,
};
use ferrex_core::api::types::{channels as wire, collections::CollectionId};
use ferrex_model::channels::{CanonicalProvider, CanonicalSeriesKey};
use ferrex_player_api::channels::{
    ChannelPresetV1, PersonalChannelCode, PersonalDelivery, PresetDescriptorV1,
    PresetSourceDefaultsV1, StandardDesktopChannelsCapabilityV1,
};

fn descriptor(preset: ChannelPresetV1) -> PresetDescriptorV1 {
    let following = preset == ChannelPresetV1::Following;
    PresetDescriptorV1 {
        preset,
        source_order: wire::SourceOrder::ShuffledRounds,
        turn_length: wire::TurnLength::OneItem,
        source_defaults: PresetSourceDefaultsV1 {
            progress_policy: if following {
                wire::ChannelProgressPolicy::Ordinary
            } else {
                wire::ChannelProgressPolicy::Independent
            },
            independent_start: (!following)
                .then_some(wire::IndependentStart::Beginning),
            caught_up: if following {
                wire::CaughtUpBehavior::Wait
            } else {
                wire::CaughtUpBehavior::Repeat
            },
            collection_processing: if following {
                wire::CollectionProcessing::AfterEpisode
            } else {
                wire::CollectionProcessing::AfterTurn
            },
        },
    }
}
fn standard_ready() -> PersonalState {
    let mut state = ready();
    let limits = state.limits.as_mut().unwrap();
    limits.processing.push(Processing::AfterEpisode);
    limits.caught_up.push(CaughtUp::Repeat);
    limits.source_orders.push(SourceOrder::Ordered);
    state.capability_checked = true;
    state.standard = Some(StandardDesktopChannelsCapabilityV1 {
        version: 1,
        presets: vec![
            descriptor(ChannelPresetV1::Following),
            descriptor(ChannelPresetV1::FavoriteReruns),
        ],
        home_summaries_version: Some(1),
        independent_selection_version: None,
        recent_activity_version: None,
    });
    state
}
fn series() -> SeriesID {
    SeriesID(Uuid::new_v4())
}
fn item(series: SeriesID) -> PickerItem {
    PickerItem {
        series_key: None,
        target: SourceTarget::Series(series),
        title: "A chosen series".into(),
        subtitle: None,
    }
}
fn read_key(effects: &[Effect], target: ReadTarget) -> ReadKey {
    effects
        .iter()
        .find_map(|effect| match effect {
            Effect::Read { key, .. } if key.target == target => {
                Some(key.clone())
            }
            _ => None,
        })
        .expect("matching read")
}
fn membership(
    state: &mut PersonalState,
    key: ReadKey,
    members: Vec<FollowMembership>,
) -> Vec<Effect> {
    let limits = state.limits.clone();
    update(
        state,
        Message::ReadCompleted {
            key,
            result: Ok(ReadResponse::Following { limits, members }),
        },
    )
}
fn write(effects: &[Effect]) -> Uuid {
    let [Effect::Write { command_id, .. }] = effects else {
        panic!("one original write");
    };
    *command_id
}
fn preview(state: &PersonalState, hint: InitializationHint) -> Preview {
    let draft = state.draft.as_ref().unwrap();
    Preview {
        id: Uuid::new_v4(),
        expires_at: i64::MAX,
        content_hash: "server-reviewed".into(),
        draft_id: draft.id,
        generation: draft.generation,
        initialization: draft
            .sources
            .iter()
            .map(|source| (source.id, hint))
            .collect(),
        forecast: ForecastView::default(),
    }
}
#[test]
fn the_guide_reopens_following_as_a_series_picker_without_writing_a_second_channel()
 {
    let mut state = standard_ready();
    let effects =
        update(&mut state, Message::NewPreset(ChannelPresetV1::Following));
    let draft_id = state.draft.as_ref().unwrap().id;
    let key = read_key(&effects, ReadTarget::Following);
    membership(&mut state, key, vec![]);
    update(&mut state, Message::Back);
    assert_eq!(state.presentation.route, Route::Directory);
    let resumed =
        update(&mut state, Message::Guide(guide::Action::ContinueDraft));
    assert_eq!(state.presentation.route, Route::Picker(draft_id));
    assert_eq!(state.presentation.picker_tab, PickerTab::Series);
    assert!(
        resumed
            .iter()
            .all(|e| matches!(e, Effect::Focus(_) | Effect::Read { .. }))
    );
    assert!(state.writes.is_empty());
    assert!(!state.save_enabled());
}

fn series_result(
    state: &mut PersonalState,
    effects: &[Effect],
    series: SeriesID,
) {
    let draft = state.draft.as_ref().unwrap().id;
    let key = read_key(effects, ReadTarget::Picker(draft, PickerTab::Series));
    update(
        state,
        Message::ReadCompleted {
            key,
            result: Ok(ReadResponse::Picker {
                items: vec![item(series)],
                next_cursor: None,
                append: false,
            }),
        },
    );
}
fn pick_series(state: &mut PersonalState, series: SeriesID) -> Vec<Effect> {
    let choice = standard::SeriesChoice::for_row(state, &item(series)).unwrap();
    update(state, Message::ChooseFollowing(choice))
}
#[test]
fn channel_following_picker_can_add_another_series_and_cannot_confirm_a_previous_choice()
 {
    use crate::domains::search::keyboard::TenFootKeyboardKey as K;
    use guide::Action as A;
    let mut state = standard_ready();
    state.following_channel = Some(Uuid::new_v4());
    state.guide.query = "Evening".into();
    let initial = update(&mut state, Message::Guide(A::FindSeries));
    assert!(standard::following_picker(&state));
    let other = series();
    series_result(&mut state, &initial, other);
    membership(
        &mut state,
        read_key(&initial, ReadTarget::Following),
        vec![],
    );
    update(&mut state, Message::Guide(A::Find));
    let old = state.guide.finding.as_ref().unwrap().0;
    update(&mut state, Message::Back);
    assert!(standard::following_picker(&state));
    update(&mut state, Message::Guide(A::Find));
    let search = state.guide.finding.as_ref().unwrap().0;
    update(&mut state, Message::Guide(A::Key(old, K::Character('O'))));
    update(
        &mut state,
        Message::Guide(A::Key(search, K::Character('M'))),
    );
    let refresh = update(&mut state, Message::Guide(A::Key(search, K::Search)));
    assert_eq!(state.presentation.series_query, "m");
    assert_eq!(state.guide.query, "Evening");
    let series = series();
    series_result(&mut state, &refresh, series);
    let offer = standard::SeriesChoice::for_row(&state, &item(series)).unwrap();
    update(&mut state, Message::Guide(A::ReviewFollow(offer.clone())));
    let first = state.guide.follow_choice.as_ref().unwrap().0;
    update(&mut state, Message::Back);
    update(&mut state, Message::Guide(A::ReviewFollow(offer)));
    let prompt = state.guide.follow_choice.as_ref().unwrap().0;
    assert_ne!(first, prompt);
    assert!(
        update(&mut state, Message::Guide(A::ConfirmFollow(first))).is_empty()
    );
    assert!(state.writes.is_empty());
    let effects = update(&mut state, Message::Guide(A::ConfirmFollow(prompt)));
    let id = write(&effects);
    assert!(
        matches!(&state.writes[&id].payload,WritePayload::Follow{series_id,..} if *series_id==series)
    );
    assert!(
        update(&mut state, Message::Guide(A::ConfirmFollow(prompt))).is_empty()
    );
    assert_eq!(state.writes.len(), 1);
    assert!(state.playback_pending.is_none());
}

fn begin_follow() -> (PersonalState, SeriesID, Uuid) {
    let mut state = standard_ready();
    let effects =
        update(&mut state, Message::NewPreset(ChannelPresetV1::Following));
    let key = read_key(&effects, ReadTarget::Following);
    membership(&mut state, key, vec![]);
    let series = series();
    series_result(&mut state, &effects, series);
    let effects = pick_series(&mut state, series);
    let id = write(&effects);
    (state, series, id)
}
fn acknowledge(
    state: &mut PersonalState,
    series: SeriesID,
    command: Uuid,
    channel: Uuid,
) -> Vec<Effect> {
    update(
        state,
        Message::WriteCompleted {
            authority: state.authority.clone().unwrap(),
            command_id: command,
            result: Ok(WriteResponse::Followed {
                series_id: series,
                canonical_series_key: CanonicalSeriesKey {
                    provider: CanonicalProvider::Tmdb,
                    series_id: 42,
                },
                channel_id: channel,
                source_id: Uuid::new_v4(),
                definition_revision: 1,
            }),
        },
    )
}
#[test]
fn standard_channel_presets_require_known_descriptor_and_actual_primary_capabilities()
 {
    let mut state = ready();
    assert!(
        update(
            &mut state,
            Message::NewPreset(ChannelPresetV1::FavoriteReruns)
        )
        .is_empty()
    );
    assert!(state.draft.is_none());
    state = standard_ready();
    state.limits.as_mut().unwrap().follow = false;
    assert!(!standard::available(&state, ChannelPresetV1::Following));
    assert!(
        update(&mut state, Message::NewPreset(ChannelPresetV1::Following))
            .is_empty()
    );
    state
        .limits
        .as_mut()
        .unwrap()
        .caught_up
        .retain(|v| *v != CaughtUp::Repeat);
    assert!(!standard::available(
        &state,
        ChannelPresetV1::FavoriteReruns
    ));
    assert!(
        update(
            &mut state,
            Message::NewPreset(ChannelPresetV1::FavoriteReruns)
        )
        .is_empty()
    );
    assert!(state.draft.is_none());
    state = standard_ready();
    state.standard.as_mut().unwrap().version = 2;
    assert!(
        update(
            &mut state,
            Message::NewPreset(ChannelPresetV1::FavoriteReruns)
        )
        .is_empty()
    );
    assert!(!standard::home_summaries_available(&state));
    state.standard.as_mut().unwrap().version = 1;
    state.standard.as_mut().unwrap().home_summaries_version = Some(2);
    assert!(!standard::home_summaries_available(&state));
    assert!(
        update(&mut state, Message::NewPreset(ChannelPresetV1::Unknown))
            .is_empty()
    );
}
#[test]
fn standard_channel_reruns_recommendation_requires_an_explicit_first_start() {
    let mut state = standard_ready();
    let effects = update(
        &mut state,
        Message::NewPreset(ChannelPresetV1::FavoriteReruns),
    );
    assert!(
        effects
            .iter()
            .all(|effect| matches!(effect, Effect::Focus(_)))
    );
    update(&mut state, Message::Choose(item(series())));
    let source = state.draft.as_ref().unwrap().sources[0].clone();
    assert_eq!(source.progress, Progress::Independent);
    assert_eq!(source.caught_up, CaughtUp::Repeat);
    assert_eq!(source.processing, Processing::AfterTurn);
    assert_eq!(source.start, None);
    state.preview = Some(preview(&state, InitializationHint::RequiresChoice));
    assert!(!state.save_enabled());
    assert!(update(&mut state, Message::Save).is_empty());
    let effects = update(
        &mut state,
        Message::SetStart(source.id, StartAt::FromOrdinary),
    );
    let draft_id = state.draft.as_ref().unwrap().id;
    let key = read_key(&effects, ReadTarget::Preview(draft_id));
    let accepted = preview(&state, InitializationHint::Initialize);
    update(
        &mut state,
        Message::ReadCompleted {
            key,
            result: Ok(ReadResponse::Preview(accepted)),
        },
    );
    let effects = update(&mut state, Message::Save);
    let [
        Effect::Write {
            payload: WritePayload::Save { draft, .. },
            ..
        },
    ] = effects.as_slice()
    else {
        panic!("reviewed create");
    };
    assert_eq!(draft.sources[0].start, Some(StartAt::FromOrdinary));
    assert!(state.playback_pending.is_none());
}
#[test]
fn standard_channel_reruns_retain_existing_cursor_and_keep_user_edits_during_capability_reads()
 {
    let mut state = standard_ready();
    update(
        &mut state,
        Message::NewPreset(ChannelPresetV1::FavoriteReruns),
    );
    let collection = CollectionId(Uuid::new_v4());
    update(
        &mut state,
        Message::Choose(PickerItem {
            series_key: None,
            target: SourceTarget::Collection(collection),
            title: "Chosen collection".into(),
            subtitle: None,
        }),
    );
    let source_id = state.draft.as_ref().unwrap().sources[0].id;
    let first =
        update(&mut state, Message::NameChanged("My evening reruns".into()));
    let earlier = preview(&state, InitializationHint::RetainExisting);
    update(&mut state, Message::SetOrder(SourceOrder::Ordered));
    update(&mut state, Message::SetCaughtUp(source_id, CaughtUp::Wait));
    let retained = state.draft.clone().unwrap();
    let effects = state.request(ReadTarget::Directory, ReadRequest::Directory);
    let key = read_key(&effects, ReadTarget::Directory);
    let limits = state.limits.clone();
    let standard = state.standard.clone();
    update(
        &mut state,
        Message::ReadCompleted {
            key,
            result: Ok(ReadResponse::DirectoryStandard {
                builder: false,
                collection_lineups: false,
                item_navigation: false,
                facts: Default::default(),
                limits,
                channels: vec![],
                standard,
                following_channel: None,
            }),
        },
    );
    assert_eq!(state.draft.as_ref().unwrap().id, retained.id);
    assert_eq!(
        state.draft.as_ref().unwrap().generation,
        retained.generation
    );
    assert_eq!(state.draft.as_ref().unwrap().title, retained.title);
    assert_eq!(
        state.draft.as_ref().unwrap().source_order,
        SourceOrder::Ordered
    );
    assert_eq!(
        state.draft.as_ref().unwrap().sources[0].caught_up,
        CaughtUp::Wait
    );
    assert!(
        update(
            &mut state,
            Message::NewPreset(ChannelPresetV1::FavoriteReruns)
        )
        .is_empty()
    );
    assert_eq!(state.draft.as_ref().unwrap().id, retained.id);
    let target = ReadTarget::Preview(retained.id);
    let current = update(
        &mut state,
        Message::ReadCompleted {
            key: read_key(&first, target.clone()),
            result: Ok(ReadResponse::Preview(earlier)),
        },
    );
    assert!(!state.save_enabled());
    let accepted = preview(&state, InitializationHint::RetainExisting);
    update(
        &mut state,
        Message::ReadCompleted {
            key: read_key(&current, target),
            result: Ok(ReadResponse::Preview(accepted)),
        },
    );
    assert!(state.save_enabled());
    let effects = update(&mut state, Message::Save);
    let [
        Effect::Write {
            payload: WritePayload::Save { draft, .. },
            ..
        },
    ] = effects.as_slice()
    else {
        panic!("retained cursor create");
    };
    assert_eq!(draft.sources[0].start, None);
    assert_eq!(
        draft.sources[0].target,
        SourceTarget::Collection(collection)
    );
}
#[test]
fn channel_picker_resolves_the_series_without_a_detail_visit_and_never_converts_open_to_follow()
 {
    let mut state = standard_ready();
    let effects =
        update(&mut state, Message::NewPreset(ChannelPresetV1::Following));
    let draft = state.draft.as_ref().unwrap().id;
    let key = read_key(&effects, ReadTarget::Picker(draft, PickerTab::Series));
    let mut row = item(series());
    let canonical = series_key(53).unwrap();
    row.series_key = Some(canonical);
    update(
        &mut state,
        Message::ReadCompleted {
            key,
            result: Ok(ReadResponse::Picker {
                items: vec![row.clone()],
                next_cursor: None,
                append: false,
            }),
        },
    );
    assert!(standard::SeriesChoice::for_row(&state, &row).is_none());
    let id = Uuid::new_v4();
    let member = || FollowMembership {
        canonical_series_key: canonical,
        channel_id: id,
        source_id: Uuid::new_v4(),
    };
    membership(
        &mut state,
        read_key(&effects, ReadTarget::Following),
        vec![member(), member()],
    );
    let open = standard::SeriesChoice::for_row(&state, &row).unwrap();
    assert_eq!(open.channel, Some(id));
    assert!(state.following.replace(vec![]));
    assert!(update(&mut state, Message::ChooseFollowing(open)).is_empty());
    let follow = standard::SeriesChoice::for_row(&state, &row).unwrap();
    assert!(state.following.replace(vec![member()]));
    assert!(update(&mut state, Message::ChooseFollowing(follow)).is_empty());
    let open = standard::SeriesChoice::for_row(&state, &row).unwrap();
    assert!(
        matches!(update(&mut state, Message::ChooseFollowing(open)).as_slice(),
        [Effect::OpenPersonal(channel)] if *channel == id)
    );
    assert!(state.writes.is_empty());
}

#[test]
fn standard_channel_following_opens_the_empty_designated_role_and_preserves_settings()
 {
    let mut state = standard_ready();
    let role = Uuid::new_v4();
    state.following_channel = Some(role);
    state.channels.push(ChannelRow {
        id: role,
        title: "Renamed without any members".into(),
        personal: true,
        archived: false,
    });
    let mut existing = board(role, 8);
    existing.title = "Renamed without any members".into();
    existing.sources.clear();
    existing.turn_size = TurnSize::EpisodeCount(7);
    state.boards.insert(role, existing);
    assert!(state.following.replace(vec![]));
    let effects =
        update(&mut state, Message::NewPreset(ChannelPresetV1::Following));
    assert!(
        matches!(effects.as_slice(), [Effect::OpenPersonal(id)] if *id == role)
    );
    assert!(state.draft.is_none());
    assert_eq!(state.boards[&role].turn_size, TurnSize::EpisodeCount(7));
    assert!(state.boards[&role].sources.is_empty());
    assert!(state.writes.is_empty());
}
#[test]
fn standard_channel_following_only_reports_a_settled_read_failure() {
    let mut state = standard_ready();
    let initial =
        update(&mut state, Message::NewPreset(ChannelPresetV1::Following));
    let failed = |key| Message::ReadCompleted {
        key,
        result: Err(PersonalChannelError::protocol(PersonalDelivery::ReadOnly)),
    };
    assert!(update(&mut state, Message::RefreshFollowing).is_empty());
    let retry = update(
        &mut state,
        failed(read_key(&initial, ReadTarget::Following)),
    );
    assert!(state.following.error.is_none());
    update(&mut state, failed(read_key(&retry, ReadTarget::Following)));
    assert!(state.following.error.is_some());
    let refreshed = update(&mut state, Message::RefreshFollowing);
    assert!(state.following.error.is_none());
    membership(
        &mut state,
        read_key(&refreshed, ReadTarget::Following),
        vec![],
    );
    assert!(state.following.loaded);
    assert!(state.writes.is_empty());
}

#[test]
fn standard_channel_following_uses_explicit_series_enrollment_and_original_uncertain_retry()
 {
    let mut state = standard_ready();
    let effects =
        update(&mut state, Message::NewPreset(ChannelPresetV1::Following));
    assert!(state.draft.as_ref().unwrap().sources.is_empty());
    assert!(update(&mut state, Message::Choose(item(series()))).is_empty());
    assert!(
        update(&mut state, Message::PickerTab(PickerTab::Collections))
            .is_empty()
    );
    let failed_key = read_key(&effects, ReadTarget::Following);
    update(
        &mut state,
        Message::ReadCompleted {
            key: failed_key,
            result: Err(PersonalChannelError::protocol(
                PersonalDelivery::ReadOnly,
            )),
        },
    );
    assert!(state.following.error.is_some());
    let retry_read = update(&mut state, Message::RefreshFollowing);
    read_key(&retry_read, ReadTarget::Following); // Initial enrollment has no write marker yet.
    // A shared detail binder clearing None must not cancel the preset read.
    update(&mut state, Message::FollowContext(None));
    assert!(state.reads.in_flight(&ReadTarget::Following));
    // Re-selecting Series also keeps a current membership read, with a new scene.
    let current = update(&mut state, Message::PickerTab(PickerTab::Series));
    assert_ne!(
        read_key(&current, ReadTarget::Following).scene,
        read_key(&effects, ReadTarget::Following).scene
    );
    membership(
        &mut state,
        read_key(&current, ReadTarget::Following),
        vec![],
    );
    assert!(
        update(
            &mut state,
            Message::Choose(PickerItem {
                series_key: None,
                target: SourceTarget::Collection(CollectionId(Uuid::new_v4())),
                title: "Not a Follow source".into(),
                subtitle: None
            })
        )
        .is_empty()
    );
    let series = series();
    series_result(&mut state, &current, series);
    assert!(update(&mut state, Message::Choose(item(series))).is_empty());
    let effects = pick_series(&mut state, series);
    let command = write(&effects);
    let original = state.writes[&command].payload.clone();
    assert!(
        matches!(original, WritePayload::Follow { series_id, expected_channel_revision: None } if series_id == series)
    );
    let authority = state.authority.clone().unwrap();
    update(
        &mut state,
        Message::WriteCompleted {
            authority: authority.clone(),
            command_id: command,
            result: Err(PersonalChannelError::protocol(
                PersonalDelivery::Uncertain,
            )),
        },
    );
    let retry = update(&mut state, Message::RetryWrite(command));
    assert_eq!(write(&retry), command);
    assert!(
        matches!(&state.writes[&command].payload, WritePayload::Follow { series_id, .. } if *series_id == series)
    );
    update(
        &mut state,
        Message::WriteCompleted {
            authority,
            command_id: command,
            result: Err(PersonalChannelError {
                code: PersonalChannelCode::UpgradeRequired,
                delivery: PersonalDelivery::Rejected,
                status: Some(409),

                message: None,
            }),
        },
    );
    assert_eq!(state.writes[&command].phase, WritePhase::Uncertain);
    assert!(
        update(&mut state, Message::Choose(item(SeriesID(Uuid::new_v4()))))
            .is_empty()
    );
    assert_eq!(state.writes.len(), 1);
    assert!(state.draft.as_ref().unwrap().sources.is_empty());
}
#[test]
fn standard_channel_late_follow_receipt_cannot_reenroll_a_removed_source() {
    let (mut state, series, command) = begin_follow();
    let old = state.request(ReadTarget::Following, ReadRequest::Following);
    let refresh = acknowledge(&mut state, series, command, Uuid::new_v4());
    assert!(refresh.iter().all(|effect| !matches!(
        effect,
        Effect::Playback { .. } | Effect::Write { .. }
    )));
    assert!(state.following.get(series).is_none());
    let effects =
        membership(&mut state, read_key(&old, ReadTarget::Following), vec![]);
    assert!(!state.following.loaded); // Pre-receipt response cannot settle the preset.
    let current = read_key(&effects, ReadTarget::Following);
    let effects = membership(&mut state, current, vec![]);
    assert!(state.following.loaded);
    assert!(state.following.get(series).is_none());
    assert!(state.preset_follow.is_none());
    assert!(
        state
            .error
            .as_ref()
            .unwrap()
            .contains("not currently enrolled")
    );
    assert!(effects.is_empty());
    assert!(matches!(state.presentation.route, Route::Picker(_)));
    assert_eq!(state.writes[&command].phase, WritePhase::Committed);
    // The receipt requests both the current membership and a fresh series page.
    // Membership alone cannot re-enable actions on the old search results.
    assert!(standard::SeriesChoice::for_row(&state, &item(series)).is_none());
    series_result(&mut state, &refresh, series);
    let new = pick_series(&mut state, series);
    assert_ne!(write(&new), command); // Only another explicit selection enrolls again.
}
#[test]
fn standard_channel_following_success_waits_for_current_projection_then_only_opens_board()
 {
    let (mut state, series, command) = begin_follow();
    let channel = Uuid::new_v4();
    let effects = acknowledge(&mut state, series, command, channel);
    assert!(matches!(state.presentation.route, Route::Picker(_)));
    assert!(state.draft.is_some());
    let member = FollowMembership {
        canonical_series_key: CanonicalSeriesKey {
            provider: CanonicalProvider::Tmdb,
            series_id: 42,
        },
        channel_id: channel,
        source_id: Uuid::new_v4(),
    };
    let effects = membership(
        &mut state,
        read_key(&effects, ReadTarget::Following),
        vec![member],
    );
    assert_eq!(state.presentation.route, Route::Board(channel));
    assert!(state.draft.is_none() && state.preset_seed.is_none());
    assert_eq!(state.following_channel, Some(channel));
    assert!(effects.iter().any(|effect| matches!(effect, Effect::Read { request: ReadRequest::Session(id), .. } if *id == channel)));
    assert!(effects.iter().all(|effect| matches!(
        effect,
        Effect::Read { .. } | Effect::Focus(_)
    )));
    assert!(state.playback_pending.is_none());
}
#[test]
fn standard_channel_canceled_following_draft_keeps_uncertain_write_without_late_navigation()
 {
    let (mut state, series, command) = begin_follow();
    let authority = state.authority.clone().unwrap();
    update(
        &mut state,
        Message::WriteCompleted {
            authority,
            command_id: command,
            result: Err(PersonalChannelError::protocol(
                PersonalDelivery::Uncertain,
            )),
        },
    );
    update(&mut state, Message::CancelEditing);
    assert!(state.draft.is_none() && state.preset_follow.is_none());
    state.limits.as_mut().unwrap().follow = false;
    assert_eq!(
        write(&update(&mut state, Message::RetryWrite(command))),
        command
    );
    let effects = acknowledge(&mut state, series, command, Uuid::new_v4());
    let key = read_key(&effects, ReadTarget::Following);
    let effects = membership(&mut state, key, vec![]);
    assert_eq!(state.presentation.route, Route::Directory);
    assert!(effects.is_empty());
    assert!(state.draft.is_none());
    assert_eq!(state.writes[&command].phase, WritePhase::Committed);
}
