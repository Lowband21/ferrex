//! A catalog session pins one verified content scope. The host checks its
//! own login and route generations before dispatch and again at completion.
//! No response here can create authority or prolong a login.

mod decode;
mod portable;
pub use portable::{CatalogDownload, CatalogOfflineEvent, CatalogSync};
mod cues;
mod lineup;
mod opening;
mod playlists;
mod queues;
pub use cues::*;
pub use lineup::*;
pub use management::*;
pub use playlists::*;
#[cfg(test)]
mod tests;
mod view;
pub use ferrex_api_types::api::types::catalog::{
    CatalogAlbumResume, CatalogEpisode, CatalogOverview, CatalogSiblingWindow,
};
pub use ferrex_api_types::api::types::catalog::{
    CatalogCard, CatalogGrid, CatalogGridQuery, Credit, CueTrack, LyricLine,
    LyricTrack, LyricWord, Lyrics, Marker, MarkerKind, MusicRoom, Outputs,
    PersonalPlaylist, Presentation, RoomAction, ScanReport, UploadInfo,
    ViewerFacts,
};
pub use opening::*;
pub use view::*;

use crate::{
    feature::{
        FeatureGrant, FeatureMethod, FeatureRequest,
        FeatureRequestError as Refusal, id,
    },
    response::{self, ResponseError as Failure},
};
use ferrex_api_types::api::{routes::v1::catalog as route, types::catalog::*};
use std::{collections::HashSet, sync::Arc};

/// Required on every catalog request, including artwork and range reads.
pub fn catalog_version() -> (String, String) {
    (VERSION_HEADER.into(), VERSION.into())
}

#[derive(Clone)]
struct Authority {
    scope: Scope,
    libraries: HashSet<LibraryId>,
}
impl Authority {
    fn new(grant: &FeatureGrant) -> Result<Self, Refusal> {
        grant.validate()?;
        let libraries = grant
            .permitted_libraries
            .iter()
            .map(|v| id(v).map(LibraryId))
            .collect::<Result<HashSet<_>, _>>()?;
        if libraries.len() != grant.permitted_libraries.len() {
            return Err(Refusal::Invalid);
        }
        Ok(Self {
            scope: Scope {
                account_id: id(&grant.account_id)?,
                server_id: id(&grant.server_id)?,
                policy_revision: grant.policy_revision,
                corpus_revision: grant.corpus_revision,
            },
            libraries,
        })
    }
    fn check(&self, current: &FeatureGrant) -> Result<(), Refusal> {
        let now = Self::new(current)?;
        if self.scope != now.scope || self.libraries != now.libraries {
            return Err(Refusal::Stale);
        }
        Ok(())
    }
}

/// Permitted directory bound to the scope that produced it.
#[derive(Clone)]
pub struct CatalogSession {
    authority: Arc<Authority>,
    libraries: Vec<CatalogLibrary>,
    controls: Option<LibraryControls>,
}

#[derive(Clone)]
enum Subject {
    Directory,
    Manage(LibraryAction),
    Discover(CatalogDiscoveryRequest, Vec<(LibraryId, LibraryFamily)>),
    Page(PageRequest),
    Grid(GridRequest),
    Changes(ChangesRequest, Option<i64>),
    Children(ChildrenRequest),
    Detail(ItemRef),
    Selection(VideoSelection, Vec<LibraryId>),
    CollectionVideo(CollectionVideoId, Vec<LibraryId>),
    Open(OpenRequest, ItemKind),
    Group(PlaylistOpen, ItemKind),
    Personal(PersonalOpen, ItemKind),
    ProfileTransfer(OpenRequest, ItemKind),
    Position(SavePosition, Option<PlaybackEvidence>),
    Viewer(ViewerEdit),
    Room(RoomRequest),
    Download(Box<portable::Intent>),
    Sync(OfflineReport),
    Playlists(LibraryId, PlaylistAction),
    Queue(Box<queues::Intent>),
}

/// Retain the original request so the decoder can check its exact subject,
/// cursor and limits before returning data or a continuation.
#[derive(Clone)]
pub struct CatalogCall {
    authority: Arc<Authority>,
    family: Option<LibraryFamily>,
    subject: Subject,
}

macro_rules! private_debug {
    ($($name:ty),+) => { $(impl std::fmt::Debug for $name {
        fn fmt(&self,f:&mut std::fmt::Formatter<'_>)->std::fmt::Result{
            f.debug_struct(stringify!($name)).finish_non_exhaustive()
        }
    })+ };
}
private_debug!(
    CatalogCall,
    CatalogSession,
    OpenedCatalogItem,
    CatalogResource,
    CatalogAnswer,
    CatalogData
);

mod management;

impl CatalogCall {
    /// Start negotiation with the currently verified grant.
    pub fn directory(grant: &FeatureGrant) -> Result<Self, Refusal> {
        Ok(Self {
            authority: Arc::new(Authority::new(grant)?),
            family: None,
            subject: Subject::Directory,
        })
    }
    fn profile_file(&self) -> bool {
        matches!(
            self.family,
            Some(LibraryFamily::Movies | LibraryFamily::Series)
        )
    }
    fn limit(&self) -> usize {
        match self.subject {
            Subject::Directory => MAX_DIRECTORY_BYTES,
            Subject::Open(_, _)
            | Subject::Group(..)
            | Subject::Personal(..)
            | Subject::ProfileTransfer(..) => MAX_MANIFEST_BYTES,
            _ => MAX_PAGE_BYTES,
        }
    }
    /// Revalidate access before handing bounded request bytes to the host.
    pub fn request(
        &self,
        current: &FeatureGrant,
    ) -> Result<FeatureRequest, Refusal> {
        self.authority.check(current)?;
        let read = |path| FeatureRequest::post_read(path, self.limit());
        match &self.subject {
            Subject::Directory => Ok(FeatureRequest::new(
                FeatureMethod::Get,
                route::LIBRARIES,
                self.limit(),
            )),
            Subject::Manage(action) => {
                let mut request = read(route::MANAGE);
                request.read_only = matches!(
                    action,
                    LibraryAction::Folders { .. }
                        | LibraryAction::Sources { .. }
                        | LibraryAction::People { .. }
                );
                request.with_body(&ManageRequest {
                    expected: self.authority.scope.clone(),
                    action: action.clone(),
                })
            }
            Subject::Discover(p, _) => read(route::DISCOVERY).with_body(p),
            Subject::Page(p) => read(route::PAGE).with_body(p),
            Subject::Grid(p) => read(route::GRID).with_body(p),
            Subject::Changes(p, _) => read(route::CHANGES).with_body(p),
            Subject::Children(p) => read(route::CHILDREN).with_body(p),
            Subject::Detail(target) => read(route::DETAIL).with_body(target),
            Subject::CollectionVideo(target, _) => {
                read(route::COLLECTION_VIDEO).with_body(target)
            }
            Subject::Selection(target, _) => {
                read(route::VIDEO_SELECTION).with_body(target)
            }
            // Opening allocates a stream lease. Automatic replay is unsafe.
            Subject::ProfileTransfer(p, _) => FeatureRequest::new(
                FeatureMethod::Post,
                route::PROFILE_OPEN,
                self.limit(),
            )
            .with_body(p),
            Subject::Personal(p, _) => FeatureRequest::new(
                FeatureMethod::Post,
                route::PERSONAL_OPEN,
                self.limit(),
            )
            .with_body(p),
            Subject::Group(p, _) => FeatureRequest::new(
                FeatureMethod::Post,
                route::PLAYLIST_OPEN,
                self.limit(),
            )
            .with_body(p),
            Subject::Open(p, _) => FeatureRequest::new(
                FeatureMethod::Post,
                route::OPEN,
                self.limit(),
            )
            .with_body(p),
            Subject::Queue(intent) => {
                let mut request =
                    read(route::PLAY_QUEUE).parameter("listening", 1);
                request.read_only = matches!(
                    &intent.request.action,
                    QueueAction::Latest | QueueAction::More { .. }
                );
                request.with_body(&intent.request)
            }
            Subject::Playlists(library, action) => {
                let mut request =
                    read(route::PLAYLISTS).parameter("listening", 1);
                request.read_only = action.read_only();
                request.with_body(&PlaylistRequest {
                    expected: self.authority.scope.clone(),
                    library: *library,
                    action: action.clone(),
                })
            }
            Subject::Download(p) => FeatureRequest::new(
                FeatureMethod::Post,
                if self.profile_file() {
                    route::PROFILE_PERMIT
                } else {
                    route::OFFLINE
                },
                self.limit(),
            )
            .with_body(&p.request),
            Subject::Sync(report) => FeatureRequest::new(
                FeatureMethod::Post,
                if self.profile_file() {
                    route::PROFILE_EVENT
                } else {
                    route::OFFLINE_EVENT
                },
                self.limit(),
            )
            .with_body(report),
            Subject::Room(p) => FeatureRequest::new(
                FeatureMethod::Post,
                route::ROOM,
                self.limit(),
            )
            .with_body(p),
            Subject::Viewer(edit) => FeatureRequest::new(
                FeatureMethod::Post,
                route::VIEWER,
                self.limit(),
            )
            .with_body(&ViewerRequest {
                expected: self.authority.scope.clone(),
                edit: edit.clone(),
            }),
            Subject::Position(command, evidence) => FeatureRequest::new(
                FeatureMethod::Post,
                route::POSITION,
                self.limit(),
            )
            .with_body(&ScopedPosition {
                evidence: evidence.clone(),
                expected: self.authority.scope.clone(),
                command: command.clone(),
            }),
        }
    }
}

impl CatalogSession {
    /// Read the directory while the host's access grant remains current.
    pub fn libraries(
        &self,
        current: &FeatureGrant,
    ) -> Result<Vec<CatalogFolder>, Refusal> {
        self.authority.check(current)?;
        Ok(self.libraries.iter().map(CatalogFolder::from).collect())
    }
    fn call(
        &self,
        library: LibraryId,
        subject: Subject,
    ) -> Result<CatalogCall, Refusal> {
        let family = self
            .libraries
            .iter()
            .find(|entry| entry.id == library && entry.enabled)
            .ok_or(Refusal::Stale)?
            .family;
        Ok(CatalogCall {
            authority: self.authority.clone(),
            family: Some(family),
            subject,
        })
    }
    /// One Home read, or a submitted search. Restricted personal libraries
    /// can never enter this request, even when this login can open them.
    pub fn discover(
        &self,
        query: Option<&str>,
    ) -> Result<CatalogCall, Refusal> {
        self.discovery_for(query, true)
    }

    /// Default visual Home. Music appears only through explicit placements,
    /// so no recording metadata or artwork enters this read.
    pub fn video_home(&self) -> Result<CatalogCall, Refusal> {
        self.discovery_for(None, false)
    }

    fn discovery_for(
        &self,
        query: Option<&str>,
        music: bool,
    ) -> Result<CatalogCall, Refusal> {
        let families = self
            .libraries
            .iter()
            .filter(|l| {
                l.enabled
                    && !l.private
                    && (l.family == LibraryFamily::MixedVideo
                        || (music && l.family == LibraryFamily::Music))
            })
            .map(|l| (l.id, l.family))
            .collect::<Vec<_>>();
        let request = CatalogDiscoveryRequest {
            expected: self.authority.scope.clone(),
            libraries: families.iter().map(|(id, _)| *id).collect(),
            recording_shelves: query.is_none()
                && self.controls.as_ref().is_some_and(|c| c.recording_shelves)
                && families
                    .iter()
                    .any(|(_, family)| *family == LibraryFamily::Music),
            query: query.map(|q| q.trim().to_owned()),
        };
        if !request.valid() {
            return Err(Refusal::Invalid);
        }
        Ok(CatalogCall {
            authority: self.authority.clone(),
            family: None,
            subject: Subject::Discover(request, families),
        })
    }

    /// Begin a title snapshot. Follow its returned continuation to advance.
    pub fn page(
        &self,
        library: &str,
        limit: u16,
    ) -> Result<CatalogCall, Refusal> {
        let library = LibraryId(id(library)?);
        let p = PageRequest {
            library,
            filter: None,
            limit,
            cursor: None,
        };
        if !p.valid() {
            return Err(Refusal::Invalid);
        }
        self.call(library, Subject::Page(p))
    }
    /// Start a projected view, such as the album shelf or translated-title search.
    pub fn browse(
        &self,
        library: &str,
        view: &str,
        query: &str,
    ) -> Result<CatalogCall, Refusal> {
        let library = LibraryId(id(library)?);
        let p = PageRequest {
            library,
            filter: Some(CatalogFilter {
                view: view.into(),
                query: query.trim().into(),
            }),
            limit: PAGE_LIMIT,
            cursor: None,
        };
        if !p.valid() {
            return Err(Refusal::Invalid);
        }
        self.call(library, Subject::Page(p))
    }

    /// Read a bounded window of a public Music or Anime library. Supply
    /// both returned revisions to keep subsequent jumps on this snapshot.
    /// When the order is independent of playback, a queue may pin just
    /// the catalog revision and receive fresh card facts on every jump.
    pub fn grid(
        &self,
        library: &str,
        query: &CatalogGridQuery,
    ) -> Result<CatalogCall, Refusal> {
        let library = LibraryId(id(library)?);
        let entry = self
            .libraries
            .iter()
            .find(|l| l.id == library && l.enabled && !l.private)
            .ok_or(Refusal::Stale)?;
        if !query.valid_for(entry.family) {
            return Err(Refusal::Invalid);
        }
        self.call(
            library,
            Subject::Grid(GridRequest {
                library,
                query: query.clone(),
            }),
        )
    }

    /// Request invalidations since a committed publication revision.
    pub fn changes(
        &self,
        library: &str,
        after: i64,
    ) -> Result<CatalogCall, Refusal> {
        self.page_changes(library, after, None)
    }

    /// Like changes(), with an optional personal revision from an open grid.
    /// The previous revision stays local so older servers see the same request.
    pub fn page_changes(
        &self,
        library: &str,
        after: i64,
        viewer_revision: Option<i64>,
    ) -> Result<CatalogCall, Refusal> {
        if after < 0 || viewer_revision.is_some_and(|v| v < 0) {
            return Err(Refusal::Invalid);
        }
        let library = LibraryId(id(library)?);
        self.call(
            library,
            Subject::Changes(
                ChangesRequest {
                    library,
                    after,
                    limit: PAGE_LIMIT,
                },
                viewer_revision,
            ),
        )
    }
    /// Begin an ordered traversal, preserving repeated children.
    pub fn children(
        &self,
        parent: &CatalogTarget,
        scheme: String,
    ) -> Result<CatalogCall, Refusal> {
        let parent = parent.reference()?;
        let p = ChildrenRequest {
            parent,
            // Keep the hydrated title and artwork window bounded on phones.
            limit: if matches!(scheme.as_str(), "season" | "episode") {
                12
            } else {
                PAGE_LIMIT
            },
            scheme,
            cursor: None,
        };
        if !p.valid() {
            return Err(Refusal::Invalid);
        }
        self.call(parent.library, Subject::Children(p))
    }
    /// Start a checked server order at the exact occurrence shown in a series header.
    /// The opener verifies the first item as well, including at position zero.
    pub fn episode_window(
        &self,
        detail: &CatalogDetail,
    ) -> Result<CatalogCall, Refusal> {
        let following = detail
            .overview
            .as_ref()
            .and_then(|o| o.following.as_ref())
            .ok_or(Refusal::Invalid)?;
        self.order_window(
            detail,
            &following.scheme,
            following.revision,
            following.position,
        )
    }

    /// Resume a specific occurrence on this album, including one on a later disc.
    pub fn album_window(
        &self,
        detail: &CatalogDetail,
    ) -> Result<CatalogCall, Refusal> {
        let track = detail
            .overview
            .as_ref()
            .and_then(|o| o.listening.as_ref())
            .ok_or(Refusal::Invalid)?;
        if detail.summary.kind != "music.release" {
            return Err(Refusal::Invalid);
        }
        self.order_window(detail, "album", track.revision, track.position)
    }

    /// One short row around an episode or song. Details for a later disc
    /// should never have to read all of the preceding recordings first.
    pub fn sibling_window(
        &self,
        detail: &CatalogDetail,
    ) -> Result<CatalogCall, Refusal> {
        let overview = detail.overview.as_ref().ok_or(Refusal::Invalid)?;
        let place = overview.siblings.ok_or(Refusal::Invalid)?;
        let (scheme, kind) = match detail.summary.kind.as_str() {
            "tv.episode" => ("episode", "tv.season"),
            "music.recording" => ("album", "music.release"),
            _ => return Err(Refusal::Invalid),
        };
        let mut links = overview.parents.iter().filter(|p| p.kind == kind);
        let parent = links.next().ok_or(Refusal::Invalid)?.target;
        if links.next().is_some()
            || place.parent != parent.item
            || parent.library != detail.summary.target.reference()?.library
        {
            return Err(Refusal::Invalid);
        }
        let request = ChildrenRequest {
            parent,
            scheme: scheme.into(),
            limit: 6,
            cursor: place.position.checked_sub(3).map(|after| OrderCursor {
                parent,
                scheme: scheme.into(),
                revision: place.revision,
                after,
            }),
        };
        if !request.valid() {
            return Err(Refusal::Invalid);
        }
        self.call(parent.library, Subject::Children(request))
    }

    /// Start at this exact episode instead of the series' suggested play.
    /// The caller checks that the first returned occurrence and snapshot
    /// still match, even if the requested position was zero.
    pub fn episode_continuation(
        &self,
        detail: &CatalogDetail,
    ) -> Result<CatalogCall, Refusal> {
        let episode = detail.summary.target.reference()?;
        let overview = detail.overview.as_ref().ok_or(Refusal::Invalid)?;
        let at = overview.episode_order.as_ref().ok_or(Refusal::Invalid)?;
        let mut series = overview
            .parents
            .iter()
            .filter(|row| row.kind == "tv.series");
        let parent = series.next().ok_or(Refusal::Invalid)?.target;
        if series.next().is_some()
            || parent.library != episode.library
            || parent.item != at.parent
            || episode == parent
            || detail.summary.kind != "tv.episode"
            || !detail.summary.available
            || at.revision < 0
            || i32::try_from(at.position).is_err()
            || !matches!(
                at.scheme.as_str(),
                "story"
                    | "episode"
                    | "absolute"
                    | "broadcast"
                    | "disc"
                    | "release"
                    | "chronological"
            )
        {
            return Err(Refusal::Invalid);
        }
        self.window_from(parent, &at.scheme, at.revision, at.position)
    }

    fn order_window(
        &self,
        detail: &CatalogDetail,
        scheme: &str,
        revision: i64,
        position: u32,
    ) -> Result<CatalogCall, Refusal> {
        let parent = detail.summary.target.reference()?;
        if !detail.orderings.iter().any(|s| s == scheme) {
            return Err(Refusal::Invalid);
        }
        self.window_from(parent, scheme, revision, position)
    }

    fn window_from(
        &self,
        parent: ItemRef,
        scheme: &str,
        revision: i64,
        position: u32,
    ) -> Result<CatalogCall, Refusal> {
        let request = ChildrenRequest {
            parent,
            scheme: scheme.to_owned(),
            limit: PAGE_LIMIT,
            cursor: position.checked_sub(1).map(|after| OrderCursor {
                parent,
                scheme: scheme.to_owned(),
                revision,
                after,
            }),
        };
        if !request.valid() {
            return Err(Refusal::Invalid);
        }
        self.call(parent.library, Subject::Children(request))
    }

    fn video_libraries(&self) -> Result<Vec<LibraryId>, Refusal> {
        let libraries = self
            .libraries
            .iter()
            .filter(|l| {
                l.enabled
                    && l.family == LibraryFamily::MixedVideo
                    && self.authority.libraries.contains(&l.id)
            })
            .map(|l| l.id)
            .collect::<Vec<_>>();
        if libraries.is_empty() {
            return Err(Refusal::Unsupported);
        }
        Ok(libraries)
    }
    /// Follow the exact member through this account's enabled directory.
    pub fn collection_video(
        &self,
        kind: &str,
        member: &str,
    ) -> Result<CatalogCall, Refusal> {
        let member =
            collection_video_id(kind, id(member)?).ok_or(Refusal::Invalid)?;
        Ok(CatalogCall {
            authority: self.authority.clone(),
            family: Some(LibraryFamily::MixedVideo),
            subject: Subject::CollectionVideo(member, self.video_libraries()?),
        })
    }
    /// Resolve the selected cut through the guest's own grants and directory.
    /// The answer is an ordinary detail with only the identified rendition.
    pub fn selected_video(
        &self,
        item: &str,
        file: &str,
        episode: bool,
    ) -> Result<CatalogCall, Refusal> {
        let selection = VideoSelection {
            item: id(item)?,
            file: id(file)?,
            episode,
        };
        let libraries = self.video_libraries()?;
        Ok(CatalogCall {
            authority: self.authority.clone(),
            family: Some(LibraryFamily::MixedVideo),
            subject: Subject::Selection(selection, libraries),
        })
    }

    /// Read artwork, credits and available choices for a target.
    pub fn detail(
        &self,
        target: &CatalogTarget,
    ) -> Result<CatalogCall, Refusal> {
        let target = target.reference()?;
        self.call(target.library, Subject::Detail(target))
    }
    /// Change only this viewer's spoiler preference for the selected series.
    pub fn episode_titles(
        &self,
        target: &CatalogTarget,
        viewer: &ViewerFacts,
        hide: bool,
    ) -> Result<CatalogCall, Refusal> {
        let mut call = self.edit_viewer(
            target,
            viewer.revision,
            viewer.favorite,
            viewer.rating,
            viewer.lyric_offset_ms,
            viewer.dialogue.clone(),
        )?;
        if call.family != Some(LibraryFamily::MixedVideo) {
            return Err(Refusal::Unsupported);
        }
        if let Subject::Viewer(edit) = &mut call.subject {
            edit.hide_episode_titles = Some(hide);
        }
        Ok(call)
    }

    /// Choose which placement sequence drives Play and Home for this series.
    pub fn choose_order(
        &self,
        target: &CatalogTarget,
        viewer: &ViewerFacts,
        scheme: String,
    ) -> Result<CatalogCall, Refusal> {
        if !anime_order(&scheme) || !(0..i64::MAX).contains(&viewer.revision) {
            return Err(Refusal::Invalid);
        }
        let reference = target.reference()?;
        if self
            .controls
            .as_ref()
            .is_some_and(|c| c.anime_profiles.contains(&reference.library))
        {
            let call = self.call(
                reference.library,
                Subject::Viewer(ViewerEdit {
                    target: reference,
                    revision: viewer.revision,
                    watch_order: Some(scheme),
                    favorite: false,
                    rating: 0,
                    lyric_offset_ms: 0,
                    dialogue: None,
                    hide_episode_titles: None,
                }),
            )?;
            return if call.family == Some(LibraryFamily::Series) {
                Ok(call)
            } else {
                Err(Refusal::Unsupported)
            };
        }
        let mut call = self.edit_viewer(
            target,
            viewer.revision,
            viewer.favorite,
            viewer.rating,
            viewer.lyric_offset_ms,
            viewer.dialogue.clone(),
        )?;
        if call.family != Some(LibraryFamily::MixedVideo) {
            return Err(Refusal::Unsupported);
        }
        if let Subject::Viewer(edit) = &mut call.subject {
            edit.watch_order = Some(scheme);
        }
        Ok(call)
    }

    /// A deliberate, non-replayable action on an explicitly granted room.
    pub fn room(
        &self,
        target: &CatalogTarget,
        room: MusicRoom,
        action: RoomAction,
    ) -> Result<CatalogCall, Refusal> {
        self.room_command(target, room, action, None)
    }

    /// Move between two granted queues using the remote queue owner's
    /// operation. The client cannot submit queue IDs or remote URIs.
    pub fn transfer_room(
        &self,
        target: &CatalogTarget,
        from: MusicRoom,
        destination: MusicRoom,
    ) -> Result<CatalogCall, Refusal> {
        self.room_command(target, from, RoomAction::Transfer, Some(destination))
    }
    fn room_command(
        &self,
        target: &CatalogTarget,
        room: MusicRoom,
        action: RoomAction,
        destination: Option<MusicRoom>,
    ) -> Result<CatalogCall, Refusal> {
        let target = target.reference()?;
        if !room.valid()
            || (action == RoomAction::Transfer) != destination.is_some()
            || destination
                .as_ref()
                .is_some_and(|to| !to.valid() || to.key == room.key)
            || matches!(action, RoomAction::Louder | RoomAction::Quieter)
                && !room.volume
        {
            return Err(Refusal::Invalid);
        }
        let call = self.call(
            target.library,
            Subject::Room(RoomRequest {
                expected: self.authority.scope.clone(),
                target,
                room,
                destination,
                action,
            }),
        )?;
        if call.family != Some(LibraryFamily::Music) {
            return Err(Refusal::Unsupported);
        }
        Ok(call)
    }

    /// Save only user-controlled fields, using the last received edit revision.
    pub fn edit_viewer(
        &self,
        target: &CatalogTarget,
        revision: i64,
        favorite: bool,
        rating: u8,
        lyric_offset_ms: i32,
        dialogue: Option<String>,
    ) -> Result<CatalogCall, Refusal> {
        if !(0..i64::MAX).contains(&revision)
            || rating > 5
            || lyric_offset_ms.unsigned_abs() > 30_000
        {
            return Err(Refusal::Invalid);
        }
        let target = target.reference()?;
        if dialogue
            .as_deref()
            .is_some_and(|code| !valid_dialogue(code))
        {
            return Err(Refusal::Invalid);
        }
        let edit = ViewerEdit {
            target,
            revision,
            favorite,
            rating,
            lyric_offset_ms,
            dialogue,
            watch_order: None,
            hide_episode_titles: None,
        };
        let call = self.call(target.library, Subject::Viewer(edit))?;
        if call.family == Some(LibraryFamily::Series)
            && self
                .controls
                .as_ref()
                .is_some_and(|c| c.anime_profiles.contains(&target.library))
            && !favorite
            && rating == 0
            && lyric_offset_ms == 0
        {
            return Ok(call);
        }
        if !matches!(
            call.family,
            Some(LibraryFamily::Music | LibraryFamily::MixedVideo)
        ) {
            return Err(Refusal::Unsupported);
        }
        Ok(call)
    }
    /// Request a supported experience for a known, available item.
    pub fn open(
        &self,
        summary: &CatalogTitle,
        options: CatalogOptions,
    ) -> Result<CatalogCall, Refusal> {
        let target = summary.target.reference()?;
        let kind =
            ItemKind::from_code(&summary.kind).ok_or(Refusal::Unsupported)?;
        if !summary.available
            || !Content::ALL.iter().any(|&content| {
                options
                    .outputs
                    .select(kind, content, options.presentation)
                    .is_some()
            })
        {
            return Err(Refusal::Unsupported);
        }
        let edition = options
            .edition
            .as_deref()
            .map(id)
            .transpose()?
            .map(EditionId);
        let rendition = options
            .rendition
            .as_deref()
            .map(id)
            .transpose()?
            .map(RenditionId);
        let call = self.call(
            target.library,
            Subject::Open(
                OpenRequest {
                    target,
                    edition,
                    rendition,
                    presentation: options.presentation,
                    outputs: options.outputs,
                },
                kind,
            ),
        )?;
        if !call.family.is_some_and(|f| f.accepts_kind(kind)) {
            return Err(Refusal::Invalid);
        }
        Ok(call)
    }
}

/// A decoded response and its only valid continuation.
#[derive(Clone)]
pub struct CatalogAnswer {
    /// Validated response value.
    pub data: CatalogData,
    /// Request the following window under the same grant.
    pub next: Option<CatalogCall>,
}

/// The requested view or acknowledgement.
#[derive(Clone)]
pub enum CatalogData {
    /// A verified directory.
    Directory(CatalogSession),
    /// A scoped management response.
    Managed(CatalogManaged),
    /// An account playlist page or edit result.
    Playlists(CatalogPlaylists),
    /// A solo transfer cannot move a synchronized player. Choose a
    /// destination in Devices or resume a new personal queue.
    DeviceQueue,
    /// A save acknowledgement, an empty queue, or a complete restart point.
    Queue {
        /// Present only on the final, fully verified read.
        lineup: Option<CatalogLineup>,
        /// Position for this occurrence and verified source revision.
        position_ms: Option<u64>,
    },
    /// Current locally hosted rows on Home or Search.
    Shelves(Vec<CatalogShelf>),
    /// A title window.
    Page(CatalogPage),
    /// An invalidation window.
    Changes(CatalogChanges),
    /// An ordering window.
    Children(CatalogChildren),
    /// One item's detail.
    Detail(CatalogDetail),
    /// An open plan.
    Opened(OpenedCatalogItem),
    /// A position acknowledgement.
    Receipt(CatalogReceipt),
    /// Permission to keep the selected representation temporarily.
    Download(Box<CatalogDownload>),
    /// Receipt of an offline playback.
    Sync(CatalogSync),
}
