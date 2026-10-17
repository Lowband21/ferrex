//! Stable collection/channel presentation. Authoring never touches programming.
mod files;
mod view;
use super::{messages::UiMessage, types::ViewState};
use crate::{
    common::messages::{
        ContentTaskAuthority, DomainMessage, DomainUpdateResult,
    },
    state::State,
};
use ferrex_player_api::{
    artwork::*,
    history::{Delivery, HistoryError, HistoryFailure},
};
use iced::{Task, widget::image::Handle};
use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
};
use uuid::Uuid;
pub use view::{editor_view, entity_image, entry};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Entity {
    Collection(Uuid),
    Channel(Uuid),
}
impl Entity {
    fn parts(self) -> (ArtworkEntity, Uuid) {
        match self {
            Self::Collection(id) => (ArtworkEntity::Collection, id),
            Self::Channel(id) => (ArtworkEntity::Channel, id),
        }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Variant {
    Poster,
    Backdrop,
    Thumbnail,
}
impl Variant {
    fn index(self) -> usize {
        match self {
            Self::Poster => 0,
            Self::Backdrop => 1,
            Self::Thumbnail => 2,
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::Poster => "Poster",
            Self::Backdrop => "Backdrop",
            Self::Thumbnail => "Thumbnail",
        }
    }
}
#[derive(Debug, Default)]
pub struct ArtworkState {
    authority: Option<ContentTaskAuthority>,
    generation: Uuid,
    session: Option<ArtworkSession>,
    negotiated: bool,
    negotiating: bool,
    pub presentations: HashMap<Entity, ArtworkPresentation>,
    pending: HashSet<Entity>,
    failed: HashSet<Entity>,
    cleanup_notice: Option<Entity>,
    route: Option<Entity>,
    pub editor: Option<Editor>,
}
#[derive(Debug, Clone)]
pub struct Editor {
    entity: Entity,
    title: String,
    visit: Uuid,
    base: ArtworkPresentation,
    overrides: [Option<ArtworkOverride>; 3],
    variant: Variant,
    candidates: Vec<(String, Uuid)>,
    query: String,
    uploads: Vec<Staged>,
    pending_upload: Option<files::LocalImage>,
    command: Option<UpdateArtworkRequest>,
    busy: bool,
    unknown: bool,
    conflict: bool,
    error: Option<String>,
}
#[derive(Debug, Clone)]
struct Staged {
    upload: ArtworkUpload,
    preview: Handle,
}
#[derive(Debug, Clone)]
pub enum Message {
    Negotiated(Uuid, Result<ArtworkSession, HistoryError>),
    Loaded(Uuid, Entity, Result<ArtworkPresentation, HistoryError>),
    Open(Entity, String),
    Opened(Uuid, Result<ArtworkPresentation, HistoryError>),
    Variant(Variant),
    Query(String),
    Select(Uuid),
    Automatic,
    Reset,
    Zoom(f32),
    Horizontal(f32),
    Vertical(f32),
    PickFile,
    FilePicked(Uuid, Result<Option<files::LocalImage>, String>),
    Uploaded(Uuid, Result<ArtworkUpload, HistoryError>),
    RetryUpload,
    Save,
    Saved(
        Uuid,
        Result<ArtworkPresentation, HistoryError>,
        Option<ArtworkPresentation>,
    ),
    Close,
    Closed(Uuid, Result<(), String>),
    Reload,
}
impl From<Message> for UiMessage {
    fn from(m: Message) -> Self {
        UiMessage::Artwork(m)
    }
}
fn task(
    f: impl std::future::Future<Output = Message> + Send + 'static,
) -> Task<DomainMessage> {
    Task::perform(f, |m| DomainMessage::Ui(m.into()))
}

pub fn can_edit_collection(
    state: &State,
    summary: &ferrex_core::api::types::collections::CollectionSummary,
) -> bool {
    use ferrex_core::api::types::collections::{
        CollectionKind, CollectionOwnerType,
    };
    summary.kind != CollectionKind::System
        && summary.owner.owner_type == CollectionOwnerType::User
        && ContentTaskAuthority::capture(state)
            .is_some_and(|a| summary.owner.user_id == Some(a.account_id))
}

pub fn synchronize(state: &mut State) -> Task<DomainMessage> {
    let art = &state.domains.ui.state.artwork;
    if art.authority.as_ref().is_some_and(|a| !a.is_current(state))
        || art.session.as_ref().is_some_and(|s| !s.current())
    {
        state.domains.ui.state.artwork = ArtworkState::default();
    }
    let Some(authority) = ContentTaskAuthority::capture(state) else {
        return Task::none();
    };
    let active = matches!(
        state.domains.ui.state.view,
        ViewState::CollectionDetail { .. }
            | ViewState::Library
            | ViewState::Channels
    );
    if !active {
        return Task::none();
    }
    let art = &mut state.domains.ui.state.artwork;
    art.authority.get_or_insert(authority);
    if !art.negotiated && !art.negotiating {
        art.negotiating = true;
        art.generation = Uuid::new_v4();
        let generation = art.generation;
        let session = state.companion_api.artwork_session();
        return task(
            async move { Message::Negotiated(generation, session.await) },
        );
    }
    let Some(session) = art.session.clone() else {
        return Task::none();
    };
    let mut entities = vec![];
    let route = match state.domains.ui.state.view {
        ViewState::CollectionDetail { collection_id } => {
            Some(Entity::Collection(collection_id.0))
        }
        ViewState::Channels => {
            use super::channels::authoring::personal::model::Route;
            match state.domains.ui.state.channels.personal.presentation.route {
                Route::Board(id) => Some(Entity::Channel(id)),
                _ => state
                    .domains
                    .ui
                    .state
                    .channels
                    .selected
                    .map(Entity::Channel),
            }
        }
        _ => None,
    };
    if let Some(tab) = super::collections::collections_tab(state) {
        entities.extend(
            tab.summaries
                .iter()
                .map(|s| Entity::Collection(s.identity.id.0)),
        );
    }
    entities.extend(
        state
            .domains
            .ui
            .state
            .channels
            .personal
            .channels
            .iter()
            .map(|s| Entity::Channel(s.id)),
    );
    entities.extend(
        state
            .domains
            .ui
            .state
            .channels
            .definitions
            .iter()
            .map(|s| Entity::Channel(s.id)),
    );
    entities.extend(route);
    let art = &mut state.domains.ui.state.artwork;
    if art.route != route {
        if let Some(old) = art.route {
            art.presentations.remove(&old);
            art.failed.remove(&old);
        }
        if let Some(entity) = route {
            art.presentations.remove(&entity);
            art.failed.remove(&entity);
        }
        art.route = route;
    }
    let generation = art.generation;
    let mut tasks = vec![];
    for entity in entities {
        if art.presentations.contains_key(&entity)
            || art.failed.contains(&entity)
            || art.pending.len() >= 8
            || !art.pending.insert(entity)
        {
            continue;
        }
        let session = session.clone();
        let (kind, id) = entity.parts();
        tasks.push(task(async move {
            Message::Loaded(generation, entity, session.read(kind, id).await)
        }));
        // Bound requests per UI turn; further batches follow their completions.
        if tasks.len() == 8 {
            break;
        }
    }
    Task::batch(tasks)
}

pub fn update(state: &mut State, message: Message) -> DomainUpdateResult {
    let current = state
        .domains
        .ui
        .state
        .artwork
        .authority
        .as_ref()
        .is_some_and(|a| a.is_current(state));
    if !current
        || state
            .domains
            .ui
            .state
            .artwork
            .session
            .as_ref()
            .is_some_and(|s| !s.current())
    {
        return DomainUpdateResult::task(Task::none());
    }
    let mut work = Task::none();
    let mut reload_collection = None;
    let mut restore = None;
    match message {
        Message::Negotiated(g, result) => {
            let art = &mut state.domains.ui.state.artwork;
            if art.generation == g {
                art.negotiating = false;
                art.negotiated = true;
                art.session = result.ok();
            }
        }
        Message::Loaded(g, entity, result) => {
            let art = &mut state.domains.ui.state.artwork;
            if art.generation == g {
                art.pending.remove(&entity);
                match result {
                    Ok(presentation) => {
                        art.presentations.insert(entity, presentation);
                    }
                    Err(_) => {
                        art.failed.insert(entity);
                    }
                }
            }
        }
        Message::Open(entity, title) => {
            let candidates = candidates(state, entity);
            let art = &mut state.domains.ui.state.artwork;
            if art.session.is_some() && art.editor.is_none() {
                if let Some(base) = art.presentations.get(&entity).cloned() {
                    art.editor = Some(Editor {
                        overrides: overrides(&base),
                        base,
                        entity,
                        title,
                        visit: Uuid::new_v4(),
                        variant: Variant::Poster,
                        candidates,
                        query: String::new(),
                        uploads: vec![],
                        pending_upload: None,
                        command: None,
                        busy: true,
                        unknown: false,
                        conflict: false,
                        error: None,
                    });
                    let session = art.session.clone().unwrap();
                    let visit = art.editor.as_ref().unwrap().visit;
                    let (kind, id) = entity.parts();
                    work = task(async move {
                        Message::Opened(visit, session.read(kind, id).await)
                    });
                }
            }
        }
        Message::Opened(visit, result) => {
            let art = &mut state.domains.ui.state.artwork;
            if let Some(e) = art.editor.as_mut().filter(|e| e.visit == visit) {
                e.busy = false;
                match result {
                    Ok(base) => {
                        e.overrides = overrides(&base);
                        art.presentations.insert(e.entity, base.clone());
                        e.base = base;
                        work = iced::widget::operation::focus(
                            iced::widget::Id::from("artwork-Poster"),
                        );
                    }
                    Err(_) => {
                        e.conflict = true;
                        e.error = Some("Couldn’t load the latest artwork. Close and reopen to try again.".into());
                    }
                }
            }
        }
        Message::Variant(variant) => {
            if let Some(e) = editable(state) {
                e.variant = variant;
            }
        }
        Message::Query(query) => {
            if let Some(e) = editable(state) {
                e.query = query;
            }
        }
        Message::Select(iid) => {
            if let Some(e) = editable(state) {
                e.overrides[e.variant.index()] = Some(ArtworkOverride {
                    source: ArtworkSelection::Existing { iid },
                    crop: ArtworkCrop::default(),
                });
            }
        }
        Message::Automatic => {
            if let Some(e) = editable(state) {
                e.overrides[e.variant.index()] = None;
            }
        }
        Message::Reset => {
            if let Some(e) = editable(state) {
                e.overrides = [None, None, None];
            }
        }
        Message::Zoom(value)
        | Message::Horizontal(value)
        | Message::Vertical(value) => {
            if let Some(e) = editable(state) {
                let index = e.variant.index();
                // Editing an automatic crop deliberately selects that authorized image.
                if e.overrides[index].is_none() {
                    if let Some(v) = variants(&e.base)[index] {
                        e.overrides[index] = Some(ArtworkOverride {
                            source: ArtworkSelection::Existing { iid: v.iid },
                            crop: v.crop,
                        });
                    }
                }
                if let Some(v) = &mut e.overrides[index] {
                    match message {
                        Message::Zoom(_) => {
                            let edge = (10000.0 / value.clamp(1.0, 4.0)).round()
                                as u16;
                            let cx = u32::from(v.crop.x)
                                + u32::from(v.crop.width) / 2;
                            let cy = u32::from(v.crop.y)
                                + u32::from(v.crop.height) / 2;
                            v.crop = ArtworkCrop {
                                x: cx
                                    .saturating_sub(u32::from(edge) / 2)
                                    .min(u32::from(10000 - edge))
                                    as u16,
                                y: cy
                                    .saturating_sub(u32::from(edge) / 2)
                                    .min(u32::from(10000 - edge))
                                    as u16,
                                width: edge,
                                height: edge,
                            };
                        }
                        Message::Horizontal(_) => {
                            v.crop.x = (value.clamp(0.0, 1.0)
                                * f32::from(10000 - v.crop.width))
                            .round()
                                as u16
                        }
                        Message::Vertical(_) => {
                            v.crop.y = (value.clamp(0.0, 1.0)
                                * f32::from(10000 - v.crop.height))
                            .round()
                                as u16
                        }
                        _ => {}
                    }
                }
            }
        }
        Message::PickFile => {
            if let Some(e) = editable(state) {
                e.busy = true;
                let visit = e.visit;
                work = task(async move {
                    Message::FilePicked(visit, files::pick().await)
                });
            }
        }
        Message::FilePicked(visit, result) => {
            let art = &mut state.domains.ui.state.artwork;
            if let Some(e) = art.editor.as_mut().filter(|e| e.visit == visit) {
                e.busy = false;
                match result {
                    Ok(Some(file)) => {
                        e.pending_upload = Some(file);
                        work = upload_task(art);
                    }
                    Ok(None) => {}
                    Err(error) => e.error = Some(error),
                }
            }
        }
        Message::RetryUpload => {
            work = upload_task(&mut state.domains.ui.state.artwork)
        }
        Message::Uploaded(visit, result) => {
            let art = &mut state.domains.ui.state.artwork;
            if let Some(e) = art.editor.as_mut().filter(|e| e.visit == visit) {
                e.busy = false;
                match result {
                    Ok(upload) => {
                        if let Some(file) = e.pending_upload.take() {
                            e.overrides[e.variant.index()] = Some(ArtworkOverride { source: ArtworkSelection::Upload { upload_id: upload.upload_id }, crop: ArtworkCrop::default() });
                            e.uploads.push(Staged { upload, preview: file.preview }); e.error = None;
                        }
                    }
                    Err(_) => e.error = Some("The upload wasn’t confirmed. Retry the same image, or close to discard it.".into()),
                }
            }
        }
        Message::Save => work = save_task(&mut state.domains.ui.state.artwork),
        Message::Saved(visit, result, readback) => {
            let art = &mut state.domains.ui.state.artwork;
            if let Some(e) = art.editor.as_mut().filter(|e| e.visit == visit) {
                e.busy = false;
                match result {
                    Ok(presentation) if readback.is_none() => {
                        e.unknown = true;
                        e.error = Some("The save was received, but artwork could not be refreshed. Retry the original save to finish.".into());
                        art.presentations.insert(e.entity, presentation);
                    }
                    Ok(presentation) => {
                        art.presentations.insert(
                            e.entity,
                            readback.unwrap_or_else(|| presentation.clone()),
                        );
                        e.base = presentation;
                        e.command = None;
                        e.unknown = false;
                        e.error = None;
                        e.overrides = overrides(&e.base);
                        // Cancel only uploads omitted by this accepted replacement.
                        let attached: HashSet<_> = variants(&e.base)
                            .into_iter()
                            .flatten()
                            .map(|v| v.iid)
                            .collect();
                        e.uploads.retain(|s| !attached.contains(&s.upload.iid));
                        if let Entity::Collection(id) = e.entity {
                            reload_collection = Some(ferrex_core::api::types::collections::CollectionId(id));
                        }
                        work = close_task(art);
                    }
                    Err(error) => {
                        e.unknown = error.delivery == Delivery::Uncertain;
                        e.conflict = error.failure == HistoryFailure::Conflict;
                        e.error = Some(if e.unknown { "The save wasn’t confirmed. Retry the original save before leaving." } else if e.conflict { "Artwork changed elsewhere. Your draft is preserved. Close to discard it, then reopen the latest artwork." } else { "Couldn’t save artwork. Your draft is preserved." }.into());
                        if !e.unknown {
                            e.command = None;
                        }
                    }
                }
            }
        }
        Message::Close => {
            let art = &mut state.domains.ui.state.artwork;
            if let Some(e) = art.editor.as_mut() {
                if !e.busy {
                    if e.unknown {
                        work = save_task(art);
                    } else {
                        work = close_task(art);
                    }
                }
            }
        }
        Message::Closed(visit, result) => {
            let art = &mut state.domains.ui.state.artwork;
            if let Some(e) = art.editor.as_mut().filter(|e| e.visit == visit) {
                restore = Some(e.entity);
                art.cleanup_notice = result.err().map(|_| e.entity);
                art.editor = None;
            }
        }
        Message::Reload => {
            let art = &mut state.domains.ui.state.artwork;
            if art.editor.is_none() {
                art.generation = Uuid::new_v4();
                art.presentations.clear();
                art.failed.clear();
                art.pending.clear();
            }
        }
    }
    if let Some(id) = reload_collection {
        work = Task::batch([
            work,
            super::collections::start_collection_detail_load(state, id),
        ]);
    }
    if let Some(entity) = restore {
        let scroll = match entity {
            Entity::Collection(id) => {
                super::collections::restore_collection_detail_scroll(
                    state,
                    ferrex_core::api::types::collections::CollectionId(id),
                )
            }
            Entity::Channel(id) => iced::widget::operation::scroll_to(
                iced::widget::Id::from(format!("personal-board:{id}")),
                iced::widget::scrollable::AbsoluteOffset {
                    x: 0.0,
                    y: state
                        .domains
                        .ui
                        .state
                        .channels
                        .personal
                        .presentation
                        .board_scroll,
                },
            ),
        };
        work = Task::batch([
            work,
            scroll,
            iced::widget::operation::focus(iced::widget::Id::from(format!(
                "artwork-entry:{entity:?}"
            ))),
        ]);
    }
    DomainUpdateResult::task(work)
}
fn editable(state: &mut State) -> Option<&mut Editor> {
    state.domains.ui.state.artwork.editor.as_mut().filter(|e| {
        !e.busy && !e.unknown && !e.conflict && e.pending_upload.is_none()
    })
}
fn variants(p: &ArtworkPresentation) -> [Option<&ArtworkVariant>; 3] {
    [p.poster.as_ref(), p.backdrop.as_ref(), p.thumbnail.as_ref()]
}
fn overrides(p: &ArtworkPresentation) -> [Option<ArtworkOverride>; 3] {
    variants(p).map(|v| {
        v.filter(|v| v.origin != ArtworkOrigin::Automatic).map(|v| {
            ArtworkOverride {
                source: ArtworkSelection::Existing { iid: v.iid },
                crop: v.crop,
            }
        })
    })
}
fn upload_task(art: &mut ArtworkState) -> Task<DomainMessage> {
    let Some(session) = art.session.clone() else {
        return Task::none();
    };
    let Some(e) = art.editor.as_mut().filter(|e| !e.busy) else {
        return Task::none();
    };
    let Some(file) = e.pending_upload.clone() else {
        return Task::none();
    };
    e.busy = true;
    let visit = e.visit;
    task(async move {
        Message::Uploaded(visit, session.upload(file.id, &file.bytes).await)
    })
}
fn save_task(art: &mut ArtworkState) -> Task<DomainMessage> {
    let Some(session) = art.session.clone() else {
        return Task::none();
    };
    let Some(e) = art
        .editor
        .as_mut()
        .filter(|e| !e.busy && !e.conflict && e.pending_upload.is_none())
    else {
        return Task::none();
    };
    let request = e
        .command
        .get_or_insert_with(|| UpdateArtworkRequest {
            command_id: Uuid::new_v4(),
            expected_revision: e.base.revision,
            poster: e.overrides[0].clone(),
            backdrop: e.overrides[1].clone(),
            thumbnail: e.overrides[2].clone(),
        })
        .clone();
    e.busy = true;
    let visit = e.visit;
    let (kind, id) = e.entity.parts();
    task(async move {
        let result = session.save(kind, id, &request).await;
        // Read after every original/retried command, including failures. A read
        // alone never proves an uncertain command committed.
        let readback = session.read(kind, id).await.ok();
        Message::Saved(visit, result, readback)
    })
}
fn close_task(art: &mut ArtworkState) -> Task<DomainMessage> {
    let Some(session) = art.session.clone() else {
        return Task::none();
    };
    let Some(e) = art.editor.as_mut().filter(|e| !e.busy && !e.unknown) else {
        return Task::none();
    };
    let mut uploads: Vec<_> =
        e.uploads.iter().map(|s| s.upload.upload_id).collect();
    uploads.extend(e.pending_upload.as_ref().map(|f| f.id));
    let visit = e.visit;
    e.busy = true;
    task(async move {
        let cleanup = async {
            for id in uploads {
                session.cancel(id).await.map_err(|_| ())?;
            }
            Ok::<(), ()>(())
        };
        // Unattached uploads expire server-side. Cleanup must not trap the
        // user; uncertain saves are reconciled before reaching this path.
        let result =
            tokio::time::timeout(std::time::Duration::from_secs(5), cleanup)
                .await
                .ok()
                .and_then(Result::ok)
                .ok_or_else(|| {
                    "Unused uploads will expire automatically.".into()
                });
        Message::Closed(visit, result)
    })
}
fn candidates(state: &State, entity: Entity) -> Vec<(String, Uuid)> {
    use ferrex_model::{MediaID, SeriesID};
    use rkyv::option::ArchivedOption;
    let mut media = vec![];
    if let Entity::Collection(id) = entity {
        if let Some(tab) = super::collections::collections_tab(state) {
            if let Some(items) = tab
                .item_states
                .get(&ferrex_core::api::types::collections::CollectionId(id))
            {
                media.extend(
                    items.items.iter().map(|m| (m.title.clone(), m.media_id)),
                );
            }
        }
    } else if let Entity::Channel(id) = entity {
        if let Some(board) =
            state.domains.ui.state.channels.personal.boards.get(&id)
        {
            for source in &board.sources {
                if let Some(media_id) = source_media(source) {
                    media.push((source.title.clone(), media_id));
                }
            }
        }
        if let Some(def) = state
            .domains
            .ui
            .state
            .channels
            .definitions
            .iter()
            .find(|d| d.id == id)
        {
            media.extend(
                def.preview
                    .entries
                    .iter()
                    .map(|e| (e.title.clone(), e.source_media_id)),
            );
        }
    }
    let accessor = &state.domains.ui.state.repo_accessor;
    let mut result = vec![];
    let mut seen = HashSet::new();
    if let Some(p) = state.domains.ui.state.artwork.presentations.get(&entity) {
        for v in variants(p).into_iter().flatten() {
            if seen.insert(v.iid) {
                result.push(("Current artwork".into(), v.iid));
            }
        }
    }
    for (title, media) in media {
        let media = if matches!(media, MediaID::Episode(_)) {
            accessor
                .get_episode_yoke(&media)
                .ok()
                .map(|y| MediaID::Series(SeriesID(y.get().series_id.0)))
                .unwrap_or(media)
        } else {
            media
        };
        let iid = match media {
            MediaID::Movie(_) => {
                accessor.get_movie_yoke(&media).ok().and_then(|y| {
                    match y.get().details.primary_poster_iid {
                        ArchivedOption::Some(id) => Some(id),
                        _ => None,
                    }
                })
            }
            MediaID::Series(_) => accessor
                .get_series_yoke(&media)
                .ok()
                .and_then(|y| match y.get().details.primary_poster_iid {
                    ArchivedOption::Some(id) => Some(id),
                    _ => None,
                }),
            _ => None,
        };
        if let Some(iid) = iid {
            if seen.insert(iid) {
                result.push((title, iid));
            }
        }
    }
    result
}
fn source_media(
    source: &super::channels::authoring::personal::model::DraftSource,
) -> Option<ferrex_model::MediaID> {
    source.target.media_id()
}
