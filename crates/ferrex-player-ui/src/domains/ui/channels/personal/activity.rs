//! Current-authority history reader. No timer, producer, playback or watch writes.
use super::selection::PageStatus;
use super::{Effect, PersonalState, ReadRequest, ReadResponse, model::*};
use ferrex_player_api::channels::{
    ChannelActivityItemV1, PersonalChannelError, PersonalDelivery,
    PersonalResult,
};
use uuid::Uuid;
#[derive(Debug, Clone)]
pub enum Message {
    Load(Uuid),
    More,
}
#[derive(Debug, Default)]
pub struct State {
    pub channel_id: Option<Uuid>,
    pub items: Vec<ChannelActivityItemV1>,
    pub next_cursor: Option<String>,
    pub status: PageStatus,
    pub error: Option<PersonalChannelError>,
    pub pending: Option<ReadKey>,
    pub scope: Option<(Authority, Uuid)>,
    cursor: Option<String>,
}
pub fn advertised(state: &PersonalState) -> bool {
    state.limits.is_some()
        && state.standard.as_ref().is_some_and(|cap| {
            cap.version == 1 && cap.recent_activity_version == Some(1)
        })
}
pub fn rows(state: &PersonalState) -> &[ChannelActivityItemV1] {
    let activity = &state.activity;
    if !state.visible
        || !advertised(state)
        || !matches!(activity.status, PageStatus::Loaded | PageStatus::Loading)
        || state
            .authority
            .as_ref()
            .zip(activity.scope.as_ref())
            .is_none_or(|(authority, (scope, scene))| {
                authority != scope || state.scene != *scene
            })
    {
        return &[];
    }
    &activity.items
}
pub fn update(state: &mut PersonalState, message: Message) -> Vec<Effect> {
    let (channel, cursor) = match message {
        Message::Load(channel) => (channel, None),
        Message::More => {
            let (Some(channel), Some(cursor)) = (
                state.activity.channel_id,
                state.activity.next_cursor.clone(),
            ) else {
                return vec![];
            };
            (channel, Some(cursor))
        }
    };
    if !state.visible || !advertised(state) || channel.is_nil() {
        return vec![];
    }
    let Some(authority) = state.authority.clone() else {
        return vec![];
    };
    let activity = &mut state.activity;
    if activity.pending.as_ref().is_some_and(|key| {
        key.authority == authority && key.scene == state.scene
    }) {
        return vec![];
    }
    if cursor.is_some()
        && (activity.channel_id != Some(channel)
            || activity.scope.as_ref()
                != Some(&(authority.clone(), state.scene)))
    {
        return vec![];
    }
    if cursor.is_none() {
        *activity = State {
            channel_id: Some(channel),
            ..Default::default()
        };
    }
    let key = ReadKey {
        authority,
        scene: state.scene,
        target: ReadTarget::Session(channel),
        request: Uuid::new_v4(),
        generation: Uuid::new_v4(),
    };
    activity.pending = Some(key.clone());
    activity.cursor = cursor.clone();
    activity.status = PageStatus::Loading;
    activity.error = None;
    vec![Effect::Read {
        key,
        request: ReadRequest::Activity {
            channel_id: channel,
            cursor,
        },
    }]
}
fn same_fact(a: &ChannelActivityItemV1, b: &ChannelActivityItemV1) -> bool {
    a.event_id == b.event_id
        && a.recorded_at_ms == b.recorded_at_ms
        && a.kind == b.kind
        && a.occurrence_id == b.occurrence_id
        && a.viewing_id == b.viewing_id
        && a.turn_id == b.turn_id
        && a.source_id == b.source_id
}
pub(super) fn read_completed(
    state: &mut PersonalState,
    key: ReadKey,
    result: PersonalResult<ReadResponse>,
) -> Vec<Effect> {
    let activity = &mut state.activity;
    if activity.pending.as_ref() != Some(&key) {
        return vec![];
    }
    activity.pending = None;
    if state.authority.as_ref() != Some(&key.authority)
        || state.scene != key.scene
        || !state.visible
    {
        return vec![];
    }
    match result {
        Ok(ReadResponse::Activity(Some(response)))
            if activity.channel_id == Some(response.channel_id) =>
        {
            if response.items.iter().any(|row| {
                activity
                    .items
                    .iter()
                    .find(|old| old.event_id == row.event_id)
                    .is_some_and(|old| !same_fact(old, row))
            }) {
                activity.status = PageStatus::Failed;
                activity.error = Some(PersonalChannelError::protocol(
                    PersonalDelivery::ReadOnly,
                ));
                activity.next_cursor = None;
                return vec![];
            }
            if activity.cursor.is_none() {
                activity.items = response.items;
            } else {
                for row in response.items {
                    if let Some(old) = activity
                        .items
                        .iter_mut()
                        .find(|old| old.event_id == row.event_id)
                    {
                        *old = row;
                    } else {
                        activity.items.push(row);
                    }
                }
            }
            activity.next_cursor = response.next_cursor;
            activity.scope = Some((key.authority, key.scene));
            activity.status = PageStatus::Loaded;
        }
        Ok(ReadResponse::Activity(None)) => {
            *activity = State {
                channel_id: activity.channel_id,
                status: PageStatus::Unsupported,
                ..Default::default()
            };
        }
        Err(error) => {
            activity.status = PageStatus::Failed;
            activity.error = Some(error);
            activity.next_cursor = None;
        }
        _ => {
            activity.status = PageStatus::Failed;
            activity.error = Some(PersonalChannelError::protocol(
                PersonalDelivery::ReadOnly,
            ));
            activity.next_cursor = None;
        }
    }
    vec![]
}

#[cfg(test)]
mod tests {
    use super::super::{Message as ParentMessage, tests::ready};
    use super::*;
    use ferrex_model::{MediaID, MovieID};
    use ferrex_player_api::channels::{
        ChannelActivityKindV1, ChannelActivityPageV1, ChannelSummaryItemV1,
        StandardDesktopChannelsCapabilityV1,
    };
    fn state() -> PersonalState {
        let mut state = ready();
        state.standard = Some(StandardDesktopChannelsCapabilityV1 {
            version: 1,
            presets: vec![],
            home_summaries_version: None,
            independent_selection_version: None,
            recent_activity_version: Some(1),
        });
        state
    }
    fn key(effects: &[Effect]) -> ReadKey {
        let [Effect::Read { key, .. }] = effects else {
            panic!("one read");
        };
        key.clone()
    }
    fn item() -> ChannelActivityItemV1 {
        let occurrence = Uuid::new_v4();
        ChannelActivityItemV1 {
            event_id: Uuid::new_v4(),
            recorded_at_ms: 1000,
            kind: ChannelActivityKindV1::Skipped,
            occurrence_id: occurrence,
            viewing_id: None,
            turn_id: None,
            source_id: None,
            item: Some(ChannelSummaryItemV1 {
                media_id: MediaID::Movie(MovieID(Uuid::new_v4())),
                canonical_media_key: None,
                title: "Currently authorized title".into(),
                occurrence_id: Some(occurrence),
                turn_id: None,
                source_id: None,
            }),
        }
    }
    #[test]
    fn selection_activity_history_paging_coalesces_and_reauthorizes_duplicate_display_identity()
     {
        let mut state = state();
        let channel = Uuid::new_v4();
        let row = item();
        let effects = update(&mut state, Message::Load(channel));
        assert!(update(&mut state, Message::Load(channel)).is_empty());
        let page = ChannelActivityPageV1 {
            version: 1,
            channel_id: channel,
            items: vec![row.clone()],
            next_cursor: Some("opaque-next".into()),
        };
        super::super::update(
            &mut state,
            ParentMessage::ReadCompleted {
                key: key(&effects),
                result: Ok(ReadResponse::Activity(Some(page))),
            },
        );
        let effects = update(&mut state, Message::More);
        assert!(
            matches!(&effects[0],Effect::Read { request:ReadRequest::Activity { cursor:Some(cursor),.. },.. } if cursor=="opaque-next")
        );
        let mut hidden = row.clone();
        hidden.item = None;
        let second = item();
        let page = ChannelActivityPageV1 {
            version: 1,
            channel_id: channel,
            items: vec![hidden, second],
            next_cursor: None,
        };
        super::super::update(
            &mut state,
            ParentMessage::ReadCompleted {
                key: key(&effects),
                result: Ok(ReadResponse::Activity(Some(page))),
            },
        );
        assert_eq!(state.activity.items.len(), 2);
        assert!(state.activity.items[0].item.is_none());
        assert_eq!(state.activity.items[0].event_id, row.event_id);
        assert!(state.activity.items[0].viewing_id.is_none());
        assert!(
            state.writes.is_empty()
                && state.global.get(&row.item.unwrap().media_id).is_none()
        );
        assert!(state.playback_pending.is_none());
    }
    #[test]
    fn selection_activity_history_unknown_support_is_distinct_from_known_empty_history()
     {
        let mut state = state();
        let channel = Uuid::new_v4();
        state.standard.as_mut().unwrap().recent_activity_version = Some(2);
        assert!(update(&mut state, Message::Load(channel)).is_empty());
        assert_eq!(state.activity.status, PageStatus::Idle);
        state.standard.as_mut().unwrap().recent_activity_version = Some(1);
        let effects = update(&mut state, Message::Load(channel));
        super::super::update(
            &mut state,
            ParentMessage::ReadCompleted {
                key: key(&effects),
                result: Ok(ReadResponse::Activity(None)),
            },
        );
        assert_eq!(state.activity.status, PageStatus::Unsupported);
        assert!(state.activity.scope.is_none());
        let effects = update(&mut state, Message::Load(channel));
        let page = ChannelActivityPageV1 {
            version: 1,
            channel_id: channel,
            items: vec![],
            next_cursor: None,
        };
        super::super::update(
            &mut state,
            ParentMessage::ReadCompleted {
                key: key(&effects),
                result: Ok(ReadResponse::Activity(Some(page))),
            },
        );
        assert_eq!(state.activity.status, PageStatus::Loaded);
        assert!(state.activity.scope.is_some());
    }
    #[test]
    fn selection_activity_old_history_scene_or_account_cannot_clear_new_flight_or_labels()
     {
        let mut state = state();
        let channel = Uuid::new_v4();
        let old = update(&mut state, Message::Load(channel));
        let old_key = key(&old);
        state.scene = Uuid::new_v4();
        let current = update(&mut state, Message::Load(channel));
        let current_key = key(&current);
        let page = ChannelActivityPageV1 {
            version: 1,
            channel_id: channel,
            items: vec![item()],
            next_cursor: None,
        };
        super::super::update(
            &mut state,
            ParentMessage::ReadCompleted {
                key: old_key,
                result: Ok(ReadResponse::Activity(Some(page))),
            },
        );
        assert_eq!(state.activity.pending.as_ref(), Some(&current_key));
        assert!(state.activity.items.is_empty());
        let mut authority = state.authority.clone().unwrap();
        authority.epoch = Uuid::new_v4();
        super::super::update(&mut state, ParentMessage::Bind(authority));
        let page = ChannelActivityPageV1 {
            version: 1,
            channel_id: channel,
            items: vec![item()],
            next_cursor: None,
        };
        super::super::update(
            &mut state,
            ParentMessage::ReadCompleted {
                key: current_key,
                result: Ok(ReadResponse::Activity(Some(page))),
            },
        );
        assert!(
            state.activity.items.is_empty() && state.activity.pending.is_none()
        );
    }
}
