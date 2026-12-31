//! Use the same Save operation and membership receipt as other films and
//! series. Resolve a missing local title only for an explicit member action.
use super::super::{
    collection_save::{self, CollectionSaveMessage},
    collections::{collections_tab, collections_tab_mut, member_media},
};
use super::*;
use ferrex_core::api::types::{
    catalog::collection_video_id,
    collections::{CollectionId, CollectionMemberKey},
};
use ferrex_model::{LibraryId, MediaID};

fn selected(state: &State) -> Option<(MediaID, String, LibraryId)> {
    let s = state.catalog.surface.as_ref()?;
    if !visible(state) || !s.local_video() || !s.current(state) {
        return None;
    }
    let detail = s.detail.as_ref()?;
    let title = &detail.summary;
    let alias = Uuid::parse_str(detail.collection_video.as_deref()?).ok()?;
    let library = Uuid::parse_str(&title.target.library).ok()?;
    let id = collection_video_id(&title.kind, alias)?;
    Some((id, title.title.clone(), LibraryId(library)))
}
pub(crate) fn metadata(
    state: &State,
    media: MediaID,
) -> Option<(String, LibraryId)> {
    let (id, title, library) = selected(state)?;
    (media == id).then_some((title, library))
}
pub(super) fn save(state: &mut State) -> DomainUpdateResult {
    let Some((id, _, _)) = selected(state) else {
        return none();
    };
    collection_save::update(state, CollectionSaveMessage::Open(id))
}

#[derive(Clone)]
pub struct Lookup {
    collection: CollectionId,
    key: CollectionMemberKey,
    media: MediaID,
    visit: Uuid,
    request: Uuid,
    surface: Uuid,
    play: bool,
    target: Option<CatalogTarget>,
}

pub(crate) fn lookup(
    state: &mut State,
    collection: CollectionId,
    key: CollectionMemberKey,
    media: MediaID,
    play: bool,
    visit: Uuid,
) -> Option<Task<DomainMessage>> {
    let kind = match media {
        MediaID::Movie(_) => "movie",
        MediaID::Series(_) => "series",
        MediaID::Season(_) => "season",
        MediaID::Episode(_) => "episode",
    };
    let s = state
        .catalog
        .surface
        .as_ref()
        .filter(|s| s.current(state))?;
    let call = s
        .session()?
        .collection_video(kind, &media.as_uuid().to_string())
        .ok()?;
    let connection = s.connection.clone();
    let surface = s.id;
    let request = Uuid::new_v4();
    collections_tab_mut(state)
        .workspaces
        .get_mut(&collection)?
        .media_hydration
        .lookup = request;
    Some(Task::perform(
        async move {
            match connection.exchange(&call).await.ok()?.data {
                CatalogData::Detail(detail) => Some(detail.summary.target),
                _ => None,
            }
        },
        move |target| {
            msg(Message::Member(Box::new(Lookup {
                collection,
                key: key.clone(),
                media,
                play,
                visit,
                surface,
                request,
                target,
            })))
        },
    ))
}

pub(super) fn complete(
    state: &mut State,
    answer: Lookup,
) -> DomainUpdateResult {
    let id = answer.collection;
    let Some(target) = answer.target else {
        return none();
    };
    if !matches!(state.domains.ui.state.view,ViewState::CollectionDetail{collection_id} if collection_id==id)
        || !state
            .catalog
            .surface
            .as_ref()
            .is_some_and(|s| s.id == answer.surface && s.current(state))
        || !collections_tab(state)
            .and_then(|tab| tab.workspaces.get(&id))
            .is_some_and(|w| {
                w.media_hydration.visit == answer.visit
                    && w.media_hydration.lookup == answer.request
                    && w.library_input()
                        .and_then(|input| input.rows.get_by_key(&answer.key))
                        .and_then(|m| m.catalog)
                        .is_some_and(|expected| {
                            CatalogTarget::from(expected) == target
                        })
            })
        || member_media::enabled_member(state, id, &answer.key)
            != Some(answer.media)
        || member_media::expected_library(state, id)
            .is_some_and(|l| l.0.to_string() != target.library)
    {
        return none();
    }
    let result = feed::open_title(state, target.clone());
    if answer.play
        && visible(state)
        && let Some(s) = state.catalog.surface.as_mut()
        && matches!(&s.nav.visit().route,CatalogRoute::Detail{library,item} if *library==target.library && *item==target.item)
    {
        s.play_on_open = Some(OpenPlayback::Play);
    }
    result
}
