//! Stable collection/channel presentation. Authoring never touches programming.
mod candidates;
mod desktop;
pub(in crate::domains::ui) mod files;
mod journal;
pub(crate) mod remote;
#[cfg(test)]
mod tests;
#[cfg(test)]
pub(in crate::domains::ui) use tests::seed_channel_artwork;
pub(crate) mod landscape;
mod view;
use super::{messages::UiMessage, types::ViewState};
use crate::{
    common::messages::{
        ContentTaskAuthority, DomainMessage, DomainUpdateResult,
    },
    state::State,
};
pub use desktop::editor_view;

pub(crate) fn alerts(
    state: &State,
    all: &mut Vec<super::feedback_ui::alerts::Alert>,
) {
    use super::feedback_ui::alerts::Alert;
    let Some(editor) = state.domains.ui.state.artwork.editor.as_ref() else {
        return;
    };
    if editor.busy {
        return;
    }
    let again = editor.pending_upload.is_some();
    let Some(words) = editor
        .error
        .as_deref()
        .or(again.then_some("The upload is not finished."))
    else {
        return;
    };
    let mut alert = Alert::new("Artwork", words);
    if again {
        alert = alert.ui(
            "Retry upload",
            "artwork-Retry upload",
            Message::RetryUpload,
        );
    }
    all.push(alert);
}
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
pub(crate) use view::{card_image, collection_cover};
pub use view::{entity_image, entry, offered};

#[derive(
    Debug,
    Clone,
    Copy,
    PartialEq,
    Eq,
    Hash,
    serde::Serialize,
    serde::Deserialize,
)]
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
    fn category(self) -> ArtworkImageCategory {
        match self {
            Self::Poster => ArtworkImageCategory::Poster,
            Self::Backdrop => ArtworkImageCategory::Backdrop,
            Self::Thumbnail => ArtworkImageCategory::Thumbnail,
        }
    }
    fn label(self) -> &'static str {
        match self {
            Self::Poster => "Poster",
            Self::Backdrop => "Backdrop",
            Self::Thumbnail => "Thumbnail",
        }
    }
    /// Its width for a height of one.
    fn ratio(self) -> f32 {
        match self {
            Self::Poster => 2.0 / 3.0,
            Self::Backdrop | Self::Thumbnail => 16.0 / 9.0,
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
    page: remote::Page,
    journal: Option<journal::Journal>,
    recovery: Option<journal::Record>,
    recovery_error: Option<String>,
}
#[derive(Debug, Clone)]
pub struct Editor {
    entity: Entity,
    return_entity: Entity,
    title: String,
    visit: Uuid,
    base: ArtworkPresentation,
    overrides: [Option<ArtworkOverride>; 3],
    variant: Variant,
    search: candidates::Search,
    known_sources: [Option<(Uuid, ArtworkImageCategory)>; 3],
    uploads: Vec<Staged>,
    pending_upload: Option<files::LocalImage>,
    command: Option<UpdateArtworkRequest>,
    busy: bool,
    unknown: bool,
    conflict: bool,
    error: Option<String>,
}
impl Editor {
    /// Nothing is under way or waits for an answer.
    fn is_editable(&self) -> bool {
        !self.busy
            && !self.unknown
            && !self.conflict
            && self.pending_upload.is_none()
    }

    fn has_changes(&self) -> bool {
        self.overrides != overrides(&self.base)
    }

    fn can_save(&self) -> bool {
        !self.busy
            && !self.conflict
            && self.pending_upload.is_none()
            // A retained command still needs confirmation even if its draft
            // matches the saved intent (including older no-op commands).
            && (self.command.is_some() || self.has_changes())
    }
}
#[derive(Debug, Clone)]
struct Staged {
    upload: ArtworkUpload,
    preview: Option<Handle>,
}
/// Every save completion belongs to the exact actor, journal and editor command.
#[derive(Debug, Clone)]
pub struct SaveIdentity {
    generation: Uuid,
    scope: journal::Scope,
    visit: Uuid,
    entity: Entity,
    command: UpdateArtworkRequest,
}
#[derive(Debug, Clone, Copy)]
pub struct CandidateSelection {
    request: Uuid,
    visit: Uuid,
    variant: Variant,
    iid: Uuid,
}
impl ArtworkState {
    fn accepts_save(&self, identity: &SaveIdentity) -> bool {
        self.generation == identity.generation
            && self
                .authority
                .as_ref()
                .and_then(journal::Scope::of)
                .as_ref()
                == Some(&identity.scope)
            && self
                .journal
                .as_ref()
                .is_some_and(|journal| journal.scope() == identity.scope)
            && self.editor.as_ref().is_some_and(|editor| {
                editor.visit == identity.visit
                    && editor.entity == identity.entity
                    && editor.command.as_ref() == Some(&identity.command)
            })
            && self.recovery.as_ref().is_none_or(|record| {
                record.matches(
                    &identity.scope,
                    identity.entity,
                    &identity.command,
                )
            })
    }
}
#[derive(Debug, Clone)]
pub enum Message {
    Negotiated(Uuid, Result<ArtworkSession, HistoryError>),
    RecoveryLoaded(
        Uuid,
        Result<(journal::Journal, Option<journal::Record>), String>,
    ),
    StorageFailed(SaveIdentity, String),
    Loaded(Uuid, Entity, Result<ArtworkPresentation, HistoryError>),
    Open(Entity, String),
    Remote(remote::Action),
    Opened(Uuid, Result<ArtworkPresentation, HistoryError>),
    Variant(Variant),
    Query(String),
    Select(CandidateSelection),
    Current,
    RetrySearch,
    CandidatesLoaded(
        candidates::Request,
        Result<candidates::Page, candidates::Failure>,
    ),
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
        SaveIdentity,
        Result<ArtworkPresentation, HistoryError>,
        Option<ArtworkPresentation>,
        Option<Result<(), String>>,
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

fn channel_route(state: &State) -> Option<Entity> {
    use super::channels::authoring::personal::model::Route;
    let channels = &state.domains.ui.state.channels;
    // A retained board can still exist behind the other type of channel.
    if channels.personal_finite {
        channels.selected.map(Entity::Channel)
    } else if let Route::Board(id) = channels.personal.presentation.route {
        Some(Entity::Channel(id))
    } else {
        None
    }
}

/// Channel covers and programme images belong to the same admitted page.
pub(super) fn channel_content_current(state: &State) -> bool {
    let Some(grant) = state.content_access.as_ref() else {
        return false;
    };
    let Some(scope) = state.domains.ui.state.channels.personal_content.as_ref()
    else {
        return false;
    };
    let Some(bound) = scope.snapshot.as_ref() else {
        return false;
    };
    let now = crate::host_now();
    scope.server_url == state.server_url
        && scope.account_id == grant.account_id
        && scope.is_current(state)
        && grant.is_current(now)
        && bound.is_current(now)
        && bound.account_id == grant.account_id
        && bound.server_id == grant.server_id
        && bound.policy_revision == grant.policy_revision
        && bound.corpus_revision == grant.corpus_revision
        && bound.permitted_library_ids == grant.permitted_library_ids
}

/// Transfer an optional complete answer from the currently admitted page.
/// Consume it once. Opening a board or editor must still get a fresh read.
fn take_guide_covers(state: &mut State) {
    if !channel_content_current(state) {
        return;
    }
    let ui = &mut state.domains.ui.state;
    let art = &mut ui.artwork;
    let personal = &mut ui.channels.personal;
    for row in &personal.channels {
        let Some(cover) = personal
            .guide
            .facts
            .get_mut(&row.id)
            .and_then(|f| f.artwork.take())
        else {
            continue;
        };
        let entity = Entity::Channel(row.id);
        if art.route == Some(entity)
            || art.editor.as_ref().is_some_and(|e| e.entity == entity)
            || art.pending.contains(&entity)
            || art
                .presentations
                .get(&entity)
                .is_some_and(|p| p.revision > cover.revision)
            || variants(&cover).into_iter().flatten().any(|v| {
                v.iid.is_nil() || !v.crop.is_valid() || v.image_source.is_none()
            })
        {
            continue;
        }
        art.failed.remove(&entity);
        art.presentations.insert(entity, cover);
    }
}

pub fn synchronize(state: &mut State) -> Task<DomainMessage> {
    let art = &state.domains.ui.state.artwork;
    if art.authority.as_ref().is_some_and(|a| !a.is_current(state))
        || art.session.as_ref().is_some_and(|s| !s.current())
    {
        state.domains.ui.state.artwork = ArtworkState::default();
    }
    let route = match state.domains.ui.state.view {
        ViewState::CollectionDetail { collection_id } => {
            Some(Entity::Collection(collection_id.0))
        }
        ViewState::Channels => channel_route(state),
        _ => None,
    };
    let ui = &state.domains.ui.state;
    let directory = matches!(ui.view, ViewState::Library)
        && ui.scope == super::shell_ui::Scope::Collections;
    let channels = matches!(ui.view, ViewState::Channels);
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
    // Home has its own authorized overrides. Keep retained tabs from
    // fetching covers on unrelated routes or during sign-in.
    if !directory && !channels && route.is_none() {
        return Task::none();
    }
    let Some(authority) = ContentTaskAuthority::capture(state) else {
        return Task::none();
    };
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
    // Give the visible board an artwork slot ahead of background guide cards.
    entities.extend(route);
    if directory && let Some(tab) = super::collections::collections_tab(state) {
        // Even an empty presentation is a complete answer. Older servers
        // may supply only an IID. Only those rows need individual reads.
        entities.extend(
            tab.summaries
                .iter()
                .filter(|s| s.artwork.presentation.is_none())
                .map(|s| Entity::Collection(s.identity.id.0)),
        );
    }
    if channels {
        take_guide_covers(state);
        let channels = &state.domains.ui.state.channels;
        entities.extend(
            channels
                .personal
                .channels
                .iter()
                .map(|s| Entity::Channel(s.id)),
        );
        entities
            .extend(channels.definitions.iter().map(|s| Entity::Channel(s.id)));
    }
    let art = &mut state.domains.ui.state.artwork;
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
                if art.session.is_some() {
                    let scope =
                        art.authority.as_ref().and_then(journal::Scope::of);
                    work = task(async move {
                        let loaded = tokio::task::spawn_blocking(move || {
                            let journal = journal::Journal::open(scope.ok_or_else(|| "Artwork needs a current server identity before saving.".to_owned())?)?;
                            let pending = journal.load()?;
                            Ok((journal, pending))
                        }).await.unwrap_or_else(|_| Err("Artwork recovery storage could not be opened.".into()));
                        Message::RecoveryLoaded(g, loaded)
                    });
                }
            }
        }
        Message::RecoveryLoaded(g, result) => {
            let art = &mut state.domains.ui.state.artwork;
            if art.generation == g {
                match result {
                    Ok((journal, pending)) => {
                        art.journal = Some(journal);
                        art.recovery = pending;
                        art.recovery_error = None;
                    }
                    Err(error) => art.recovery_error = Some(error),
                }
            }
        }
        Message::StorageFailed(identity, error) => {
            let art = &mut state.domains.ui.state.artwork;
            if art.accepts_save(&identity) {
                if let Some(e) = art.editor.as_mut() {
                    e.busy = false;
                    e.unknown = true;
                    e.error = Some(error);
                }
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
        Message::Remote(action) => return remote::update(state, action),
        Message::Open(entity, title) => {
            let tv = state.interface_mode.is_tenfoot()
                && matches!(state.domains.ui.state.view, ViewState::Channels);
            if tv && channel_route(state) != Some(entity) {
                return DomainUpdateResult::task(Task::none());
            }
            let art = &mut state.domains.ui.state.artwork;
            if art.session.is_some()
                && art.journal.is_some()
                && art.editor.is_none()
            {
                art.page = remote::Page::Editor;
                if let Some(pending) = art.recovery.clone() {
                    art.editor = Some(Editor {
                        entity: pending.entity, return_entity: entity, title: pending.title, visit: Uuid::new_v4(),
                        base: pending.base, overrides: [pending.command.poster.clone(), pending.command.backdrop.clone(), pending.command.thumbnail.clone()],
                        variant: Variant::Poster, search: candidates::Search::default(), known_sources: [None; 3],
                        uploads: pending.uploads.into_iter().map(|upload| Staged { upload, preview: None }).collect(),
                        pending_upload: None, command: Some(pending.command), busy: false, unknown: true, conflict: false,
                        error: Some("A previous artwork save needs confirmation. Retry the original save before editing artwork.".into()),
                    });
                } else if let Some(base) =
                    art.presentations.get(&entity).cloned()
                {
                    art.editor = Some(Editor {
                        overrides: overrides(&base),
                        base,
                        entity,
                        return_entity: entity,
                        title,
                        visit: Uuid::new_v4(),
                        variant: if tv {
                            Variant::Backdrop
                        } else {
                            Variant::Poster
                        },
                        search: candidates::Search::default(),
                        known_sources: [None; 3],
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
                            iced::widget::Id::from(format!(
                                "artwork-{}",
                                e.variant.label()
                            )),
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
            work = search_task(state, None);
        }
        Message::Query(query) => {
            work = search_task(state, Some(query));
        }
        Message::RetrySearch => {
            work = search_task(state, None);
            // The button makes room for the results. On the desktop the
            // keyboard goes on from the words above them.
            if !state.interface_mode.is_tenfoot() {
                let query = iced::widget::operation::focus("artwork-query");
                work = Task::batch([work, query]);
            }
        }
        Message::CandidatesLoaded(request, result) => {
            // The answer names a newer access policy than the grant the
            // request was sent with: the lifecycle verifies access early
            // (D6), and ignores the report if that epoch has ended.
            if matches!(result, Err(candidates::Failure::NewPolicy)) {
                work = Task::done(DomainMessage::Connection(
                    crate::connection::Message::AccessStale {
                        epoch: request.authority.authority.epoch,
                    },
                ));
            }
            if request.authority.is_current(state) {
                let art = &mut state.domains.ui.state.artwork;
                let generation = art.generation;
                if let Some(e) = art.editor.as_mut().filter(|e| {
                    !e.busy
                        && !e.unknown
                        && !e.conflict
                        && e.pending_upload.is_none()
                        && generation == request.generation
                        && e.visit == request.visit
                        && e.entity == request.entity
                        && e.variant == request.variant
                        && e.search
                            .request
                            .as_ref()
                            .is_some_and(|active| active.id == request.id)
                }) {
                    e.search.loading = false;
                    e.search.abort = None;
                    match result {
                        Ok(page) => {
                            e.search.choices = page.choices;
                            e.search.more = page.more;
                        }
                        Err(error) => {
                            e.search.error = Some(error.message().into());
                        }
                    }
                }
            }
        }
        Message::Select(token) => {
            if let Some(e) = editable(state) {
                if e.search.accepts(token, e.visit, e.variant) {
                    e.known_sources[e.variant.index()] = e
                        .search
                        .choices
                        .iter()
                        .find(|choice| choice.iid == token.iid)
                        .map(|choice| (choice.iid, choice.category));
                    e.overrides[e.variant.index()] = Some(ArtworkOverride {
                        source: ArtworkSelection::Existing { iid: token.iid },
                        crop: ArtworkCrop::default(),
                    });
                }
            }
        }
        Message::Current => {
            if let Some(e) = editable(state) {
                if let Some(current) = variants(&e.base)[e.variant.index()] {
                    e.overrides[e.variant.index()] = Some(ArtworkOverride {
                        source: ArtworkSelection::Existing { iid: current.iid },
                        crop: current.crop,
                    });
                }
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
                e.search.cancel();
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
                            e.uploads.push(Staged { upload, preview: Some(file.preview) }); e.error = None;
                        }
                    }
                    Err(_) => e.error = Some("The upload wasn’t confirmed. Retry the same image, or close to discard it.".into()),
                }
            }
        }
        Message::Save => work = save_task(&mut state.domains.ui.state.artwork),
        Message::Saved(identity, result, readback, completed) => {
            (work, reload_collection) = apply_saved(
                &mut state.domains.ui.state.artwork,
                identity,
                result,
                readback,
                completed,
            );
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
                restore = Some(e.return_entity);
                art.cleanup_notice = result.err().map(|_| e.entity);
                art.editor = None;
                art.page = remote::Page::Editor;
            }
        }
        Message::Reload => {
            let art = &mut state.domains.ui.state.artwork;
            if art.editor.is_none() {
                if art.journal.is_none() {
                    art.negotiated = false;
                    art.session = None;
                    art.recovery_error = None;
                }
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
    let editor = state.domains.ui.state.artwork.editor.as_mut();
    editor.filter(|editor| editor.is_editable())
}
fn search_task(
    state: &mut State,
    input: Option<String>,
) -> Task<DomainMessage> {
    use futures::future::{AbortHandle, Abortable};
    let art = &state.domains.ui.state.artwork;
    if !art.session.as_ref().is_some_and(ArtworkSession::current) {
        return Task::none();
    }
    let Some(authority) = ContentTaskAuthority::capture(state)
        .filter(|a| a.is_current(state) && a.snapshot.is_some())
    else {
        return Task::none();
    };
    let generation = art.generation;
    let api = state.api_service.clone();
    let Some(e) = editable(state) else {
        return Task::none();
    };
    e.search.cancel();
    if let Some(input) = input {
        e.search.query = input;
    }
    let query = e.search.query.trim().to_owned();
    if query.is_empty() {
        return Task::none();
    }
    if query.chars().count() > 256 {
        e.search.error = Some("Use at most 256 characters.".into());
        return Task::none();
    }
    let request = candidates::Request {
        id: Uuid::new_v4(),
        generation,
        visit: e.visit,
        entity: e.entity,
        variant: e.variant,
        authority,
    };
    let (abort, registration) = AbortHandle::new_pair();
    e.search.request = Some(request.clone());
    e.search.loading = true;
    e.search.abort = Some(Arc::new(candidates::AbortOnDrop(abort)));
    task(async move {
        let result = Abortable::new(
            async {
                tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                let page = api
                    .global_search(candidates::request(&query))
                    .await
                    .map_err(|_| candidates::Failure::Unavailable)?;
                candidates::project(
                    page,
                    request.authority.snapshot.as_ref().unwrap(),
                    request.variant,
                )
            },
            registration,
        )
        .await
        .unwrap_or(Err(candidates::Failure::Canceled));
        Message::CandidatesLoaded(request, result)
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
fn apply_saved(
    art: &mut ArtworkState,
    identity: SaveIdentity,
    result: Result<ArtworkPresentation, HistoryError>,
    readback: Option<ArtworkPresentation>,
    completed: Option<Result<(), String>>,
) -> (
    Task<DomainMessage>,
    Option<ferrex_core::api::types::collections::CollectionId>,
) {
    // Current root authority alone says nothing about a retired task's identity.
    // Fence every state write, including recovery retirement, before applying it.
    if !art.accepts_save(&identity) {
        return (Task::none(), None);
    }
    let mut work = Task::none();
    let mut reload_collection = None;
    if matches!(completed, Some(Ok(()))) {
        art.recovery = None;
    }
    if let Some(e) = art.editor.as_mut() {
        e.busy = false;
        if let Some(Err(error)) = completed {
            e.unknown = true;
            e.error = Some(error);
        } else {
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
                        reload_collection = Some(
                            ferrex_core::api::types::collections::CollectionId(
                                id,
                            ),
                        );
                    }
                    work = close_task(art);
                }
                Err(error) => {
                    e.unknown = error.delivery != Delivery::Rejected;
                    e.conflict = error.failure == HistoryFailure::Conflict;
                    e.error = Some(if e.unknown { "The save wasn’t confirmed. Retry the original save before leaving." } else if e.conflict { "Artwork changed elsewhere. Your draft is preserved. Close to discard it, then reopen the latest artwork." } else { "Couldn’t save artwork. Your draft is preserved." }.into());
                    if !e.unknown {
                        e.command = None;
                    }
                }
            }
        }
    }
    (work, reload_collection)
}

/// Prepare the exact editor request once; retry never generates a replacement ID.
fn prepare_save(
    art: &mut ArtworkState,
) -> Option<(SaveIdentity, journal::Record)> {
    let journal = art.journal.as_ref()?;
    let e = art.editor.as_mut().filter(|e| e.can_save())?;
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
    let identity = SaveIdentity {
        generation: art.generation,
        scope: journal.scope(),
        visit: e.visit,
        entity: e.entity,
        command: request.clone(),
    };
    let record = journal::Record::new(journal.scope(), e, request);
    e.search.cancel();
    e.busy = true;
    Some((identity, record))
}
fn save_task(art: &mut ArtworkState) -> Task<DomainMessage> {
    let Some(session) = art.session.clone() else {
        return Task::none();
    };
    let Some(journal) = art.journal.clone() else {
        return Task::none();
    };
    let Some((identity, record)) = prepare_save(art) else {
        return Task::none();
    };
    let request = identity.command.clone();
    let (kind, id) = identity.entity.parts();
    task(async move {
        let preserving = journal.clone();
        let preserved = tokio::task::spawn_blocking(move || preserving.prepare(&record))
            .await.unwrap_or_else(|_| Err("Could not preserve the original artwork save. Retry it before leaving.".into()));
        if let Err(error) = preserved {
            return Message::StorageFailed(identity, error);
        }
        let result = session.save(kind, id, &request).await;
        // Read after every original/retried command, including failures. A read
        // alone never proves an uncertain command committed.
        let readback = session.read(kind, id).await.ok();
        let terminal = result.is_ok() && readback.is_some()
            || result
                .as_ref()
                .is_err_and(|error| error.delivery == Delivery::Rejected);
        let completed = if terminal {
            Some(tokio::task::spawn_blocking(move || journal.complete(request.command_id))
                .await.unwrap_or_else(|_| Err("The save was confirmed, but recovery storage could not be updated. Retry the original save.".into())))
        } else {
            None
        };
        Message::Saved(identity, result, readback, completed)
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
    e.search.cancel();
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
