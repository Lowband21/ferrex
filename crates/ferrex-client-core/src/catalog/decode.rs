//! A response is usable only as a whole. A stale continuation or foreign
//! subject rejects the entire window before any rows reach a native host.
use super::*;
use serde::de::DeserializeOwned;

pub(super) fn ensure(condition: bool) -> Result<(), Failure> {
    condition.then_some(()).ok_or(Failure::Malformed)
}

pub(super) fn title_ok(
    s: &Summary,
    library: LibraryId,
    family: Option<LibraryFamily>,
) -> bool {
    s.target.library == library
        && !s.target.item.0.is_nil()
        && s.gap_from.is_none_or(|from| {
            s.kind == "tv.episode" && from != s.target.item && !from.0.is_nil()
        })
        && s.byline.as_deref().is_none_or(|v| {
            !v.trim().is_empty()
                && v.len() <= 512
                && !v.chars().any(char::is_control)
        })
        && !s.kind.trim().is_empty()
        && !s.title.trim().is_empty()
        && s.revision >= 0
        && s.cover_revision.is_none_or(|r| r > 0)
        && s.known_kind()
            .is_none_or(|kind| family.is_some_and(|f| f.accepts_kind(kind)))
}

struct Reply<'a> {
    status: u16,
    retry_after: Option<&'a str>,
    body: &'a [u8],
    max: usize,
    authority: &'a Authority,
}
impl Reply<'_> {
    fn read<T: DeserializeOwned>(&self) -> Result<T, Failure> {
        let reply: CatalogReply<T> = response::decode(
            self.status,
            self.retry_after,
            self.body,
            self.max,
        )?;
        ensure(reply.version == VERSION)?;
        if reply.scope != self.authority.scope {
            return Err(stale());
        }
        Ok(reply.value)
    }
}

fn stale() -> Failure {
    Failure::Conflict {
        code: Some("catalog_access_changed".into()),
    }
}

impl CatalogCall {
    /// Check the current grant, envelope and exact subject before exposing any result.
    pub fn decode(
        &self,
        current: &FeatureGrant,
        now_ms: i64,
        status: u16,
        retry_after: Option<&str>,
        body: &[u8],
    ) -> Result<CatalogAnswer, Failure> {
        self.authority.check(current).map_err(|_| stale())?;
        let reply = Reply {
            status,
            retry_after,
            body,
            max: self.limit(),
            authority: &self.authority,
        };
        let mut next = None;
        let data = match &self.subject {
            Subject::Directory => {
                let Directory {
                    access,
                    libraries,
                    withheld,
                    controls,
                } = reply.read()?;
                let s = &self.authority.scope;
                let expected = &self.authority.libraries;
                ensure(
                    access.account_id == s.account_id
                        && access.server_id == s.server_id
                        && access.corpus_revision == s.corpus_revision
                        && access.policy_revision == s.policy_revision
                        && access.verified_at < access.expires_at
                        && libraries.len() + withheld.len() == expected.len()
                        && access.permitted_library_ids.len() == expected.len()
                        && &access
                            .permitted_library_ids
                            .into_iter()
                            .collect::<HashSet<_>>()
                            == expected
                        && &libraries
                            .iter()
                            .map(|l| l.id)
                            .chain(withheld)
                            .collect::<HashSet<_>>()
                            == expected
                        && libraries.iter().all(|l| {
                            !l.name.trim().is_empty()
                                && (!l.family.private_by_default() || l.private)
                        }),
                )?;
                if let Some(controls) = &controls {
                    let mut seen = HashSet::new();
                    ensure(
                        controls.offline_days <= 30
                            && (!controls.profile_downloads
                                || controls.offline_days > 0)
                            && ((!controls.create
                                && controls.presets.is_empty())
                                || controls.scan)
                            && controls.presets.iter().all(|f| {
                                matches!(
                                    f,
                                    LibraryFamily::Music
                                        | LibraryFamily::MixedVideo
                                )
                            })
                            && controls
                                .presets
                                .iter()
                                .copied()
                                .collect::<HashSet<_>>()
                                .len()
                                == controls.presets.len()
                            && controls.anime_profiles.iter().all(|id| {
                                seen.insert(id)
                                    && libraries.iter().any(|l| {
                                        l.id == *id
                                            && l.enabled
                                            && !l.private
                                            && matches!(
                                                l.family,
                                                LibraryFamily::Movies
                                                    | LibraryFamily::Series
                                            )
                                    })
                            })
                            && controls.owned.iter().all(|id| {
                                seen.insert(id)
                                    && libraries.iter().any(|l| {
                                        l.id == *id
                                            && l.enabled
                                            && l.private
                                            && l.family
                                                == LibraryFamily::PersonalVideos
                                    })
                            }),
                    )?;
                }
                CatalogData::Directory(CatalogSession {
                    controls,
                    authority: self.authority.clone(),
                    libraries,
                })
            }
            Subject::Manage(action) => {
                let (result, following) =
                    management::decode(&self.authority, action, reply.read()?)?;
                next = following;
                CatalogData::Managed(result)
            }
            Subject::Queue(intent) => {
                let (data, following) =
                    self.decode_queue(intent, reply.read()?)?;
                next = following;
                data
            }
            Subject::Playlists(library, action) => {
                let (page, following) =
                    self.decode_playlists(*library, action, reply.read()?)?;
                next = following;
                CatalogData::Playlists(page)
            }
            Subject::Discover(request, families) => {
                let entries: Vec<CatalogDiscoveryEntry> = reply.read()?;
                CatalogData::Shelves(shelves(
                    entries,
                    request.query.is_some(),
                    request.recording_shelves,
                    families,
                )?)
            }
            Subject::Grid(p) => {
                let page: GridPage = reply.read()?;
                let query = &p.query;
                let grid = &page.grid;
                let expected = grid
                    .total
                    .saturating_sub(query.offset)
                    .min(u32::from(query.limit));
                let mut ids = HashSet::new();
                ensure(
                    page.library == p.library
                        && page.revision >= 0
                        && grid.viewer_revision.is_some_and(|v| v >= 0)
                        && grid.offset == query.offset
                        && grid.valid_groups()
                        && query.revision.is_none_or(|r| r == page.revision)
                        && query
                            .viewer_revision
                            .is_none_or(|r| Some(r) == grid.viewer_revision)
                        && page.entries.len() == expected as usize
                        && grid.cards.len() == page.entries.len()
                        && grid.cards.iter().all(CatalogCard::valid)
                        && page.entries.iter().all(|s| {
                            title_ok(s, p.library, self.family)
                                && ids.insert(s.target.item)
                        }),
                )?;
                CatalogData::Page(CatalogPage {
                    library: p.library.0.to_string(),
                    revision: page.revision,
                    titles: page.entries.into_iter().map(Into::into).collect(),
                    terms: Vec::new(),
                    grid: Some(page.grid),
                })
            }
            Subject::Page(p) => {
                let page: Page = reply.read()?;
                let mut ids = HashSet::new();
                ensure(
                    page.library == p.library
                        && page.revision >= 0
                        && page.terms.len() <= 36
                        && page.terms.iter().all(|term| {
                            !term.trim().is_empty()
                                && term.len() <= 256
                                && !term.chars().any(char::is_control)
                        })
                        && page.entries.len() <= usize::from(p.limit)
                        && p.cursor.as_ref().is_none_or(|c| {
                            c.revision == page.revision
                                && !page.entries.is_empty()
                                && !page
                                    .entries
                                    .iter()
                                    .any(|s| s.target.item == c.after)
                        })
                        && page.entries.iter().all(|s| {
                            title_ok(s, p.library, self.family)
                                && ids.insert(s.target.item)
                        }),
                )?;
                if let Some(c) = page.next {
                    ensure(
                        c.library == page.library
                            && c.filter == p.filter
                            && c.viewer_revision.is_none_or(|head| head >= 0)
                            && p.cursor.as_ref().is_none_or(|prior| {
                                prior.viewer_revision == c.viewer_revision
                            })
                            && c.revision == page.revision
                            && page
                                .entries
                                .last()
                                .is_some_and(|s| c.after == s.target.item),
                    )?;
                    next = Some(Subject::Page(PageRequest {
                        cursor: Some(c),
                        ..p.clone()
                    }));
                }
                CatalogData::Page(CatalogPage {
                    library: page.library.0.to_string(),
                    revision: page.revision,
                    terms: page.terms,
                    grid: None,
                    titles: page.entries.into_iter().map(Into::into).collect(),
                })
            }
            Subject::Changes(p, viewer_revision) => {
                let changes: Changes = reply.read()?;
                ensure(
                    changes.library == p.library
                        && changes.viewer_revision.is_none_or(|v| v >= 0)
                        && changes.entries.len() <= usize::from(p.limit)
                        && changes.head >= changes.through
                        && changes.through >= p.after,
                )?;
                let mut previous = p.after;
                let mut ids = HashSet::new();
                let mut entries = Vec::new();
                for c in changes.entries {
                    ensure(
                        !changes.reset
                            && c.target.library == p.library
                            && !c.target.item.0.is_nil()
                            && ids.insert(c.target.item)
                            && c.revision > previous
                            && c.revision <= changes.through,
                    )?;
                    previous = c.revision;
                    entries.push(CatalogInvalidation {
                        target: c.target.into(),
                        revision: c.revision,
                        removed: c.removed,
                    });
                }
                if changes.reset {
                    ensure(changes.through == changes.head)?;
                } else {
                    ensure(previous == changes.through)?;
                    if previous < changes.head {
                        ensure(previous > p.after)?;
                        next = Some(Subject::Changes(
                            ChangesRequest {
                                after: previous,
                                ..p.clone()
                            },
                            *viewer_revision,
                        ));
                    }
                }
                // Never interrupt a paged catalog delta. At an unchanged
                // head, only a pinned grid needs this personal refresh.
                let activity = changes.head == p.after
                    && viewer_revision
                        .zip(changes.viewer_revision)
                        .is_some_and(|(old, new)| old != new);
                CatalogData::Changes(CatalogChanges {
                    library: p.library.0.to_string(),
                    head: changes.head,
                    through: changes.through,
                    reset: changes.reset || activity,
                    entries,
                })
            }
            Subject::Children(p) => {
                let children: Children = reply.read()?;
                ensure(
                    children.parent == p.parent
                        && children.revision >= 0
                        && children.entries.len() <= usize::from(p.limit)
                        && (children.cards.is_empty()
                            || (children.cards.len() == children.titles.len()
                                && children
                                    .cards
                                    .iter()
                                    .all(CatalogCard::valid)))
                        && p.cursor.as_ref().is_none_or(|c| {
                            c.revision == children.revision
                                && !children.entries.is_empty()
                        }),
                )?;
                let mut tv_children = HashSet::new();
                let page = if children.titles.is_empty()
                    && !children.entries.is_empty()
                {
                    None
                } else {
                    ensure(
                        children.titles.len() == children.entries.len()
                            && children
                                .titles
                                .iter()
                                .zip(&children.entries)
                                .all(|(title, placement)| {
                                    title.target == placement.child
                                        && title_ok(
                                            title,
                                            p.parent.library,
                                            self.family,
                                        )
                                        && match (
                                            self.family,
                                            p.scheme.as_str(),
                                        ) {
                                            (
                                                Some(LibraryFamily::Series),
                                                "season",
                                            ) => {
                                                title.kind == "tv.season"
                                                    && tv_children.insert(
                                                        title.target.item,
                                                    )
                                            }
                                            (
                                                Some(LibraryFamily::Series),
                                                "episode" | "story"
                                                | "broadcast" | "disc"
                                                | "release" | "chronological"
                                                | "absolute" | "extras",
                                            ) => {
                                                title.kind == "tv.episode"
                                                    && tv_children.insert(
                                                        title.target.item,
                                                    )
                                            }
                                            _ => true,
                                        }
                                }),
                    )?;
                    Some(CatalogPage {
                        library: p.parent.library.0.to_string(),
                        revision: children.revision,
                        terms: Vec::new(),
                        grid: None,
                        titles: children
                            .titles
                            .into_iter()
                            .map(Into::into)
                            .collect(),
                    })
                };
                let mut previous = p.cursor.as_ref().map(|c| c.after);
                let mut ids = HashSet::new();
                let mut entries = Vec::new();
                for c in children.entries {
                    ensure(
                        c.parent == p.parent
                            && c.child.library == p.parent.library
                            && c.child != p.parent
                            && !c.id.0.is_nil()
                            && !c.child.item.0.is_nil()
                            && ids.insert(c.id)
                            && c.edition.is_none_or(|e| !e.0.is_nil())
                            && c.scheme == p.scheme
                            && i32::try_from(c.position).is_ok()
                            && previous.is_none_or(|v| v < c.position),
                    )?;
                    previous = Some(c.position);
                    entries.push(CatalogPlacement {
                        id: c.id.0.to_string(),
                        position: c.position,
                        child: c.child.into(),
                        edition: c.edition.map(|e| e.0.to_string()),
                    });
                }
                if let Some(c) = children.next {
                    ensure(
                        !entries.is_empty()
                            && previous == Some(c.after)
                            && c.revision == children.revision,
                    )?;
                    let continuation = ChildrenRequest {
                        cursor: Some(c),
                        ..p.clone()
                    };
                    ensure(continuation.valid())?;
                    next = Some(Subject::Children(continuation));
                }
                CatalogData::Children(CatalogChildren {
                    parent: p.parent.into(),
                    scheme: p.scheme.clone(),
                    revision: children.revision,
                    page,
                    entries,
                    cards: children.cards,
                })
            }
            Subject::Detail(_)
            | Subject::Viewer(_)
            | Subject::Room(_)
            | Subject::CollectionVideo(_, _)
            | Subject::Selection(_, _) => {
                let detail: Detail = reply.read()?;
                ensure(detail.collection_video.is_none_or(|alias| {
                    self.family == Some(LibraryFamily::MixedVideo)
                        && detail.summary.available
                        && collection_video_id(&detail.summary.kind, alias)
                            .is_some()
                }))?;
                let target = match &self.subject {
                    Subject::Detail(target)
                    | Subject::Viewer(ViewerEdit { target, .. })
                    | Subject::Room(RoomRequest { target, .. }) => target,
                    Subject::CollectionVideo(media, libraries) => {
                        ensure(
                            detail.summary.available
                                && libraries
                                    .contains(&detail.summary.target.library)
                                && detail.collection_video
                                    == Some(*media.as_uuid())
                                && collection_video_id(
                                    &detail.summary.kind,
                                    *media.as_uuid(),
                                ) == Some(*media),
                        )?;
                        &detail.summary.target
                    }
                    Subject::Selection(selection, libraries) => {
                        let target = &detail.summary.target;
                        ensure(
                            target.item.0 == selection.item
                                && libraries.contains(&target.library)
                                && detail.summary.known_kind()
                                    == Some(selection.kind())
                                && detail.summary.available
                                && matches!(detail.renditions.as_slice(),[r] if r.available && r.content.video()),
                        )?;
                        target
                    }
                    _ => return Err(stale()),
                };
                let mut ids = HashSet::new();
                let mut slots = HashSet::new();
                let mut schemes = HashSet::new();
                ensure(
                    detail.themes.len() <= 8
                        && detail.themes.iter().all(|link| {
                            let library = link.song.target.library;
                            self.family == Some(LibraryFamily::MixedVideo)
                                && library != target.library
                                && self.authority.libraries.contains(&library)
                                && matches!(
                                    link.role.as_str(),
                                    "opening" | "ending" | "insert" | "theme"
                                )
                                && link.song.known_kind()
                                    == Some(ItemKind::Recording)
                                && link.song.available
                                && title_ok(
                                    &link.song,
                                    library,
                                    Some(LibraryFamily::Music),
                                )
                        }),
                )?;
                ensure(
                    detail.summary.target == *target
                        && title_ok(
                            &detail.summary,
                            target.library,
                            self.family,
                        )
                        && detail.media.as_ref().is_none_or(|notes| {
                            notes.viewer.as_ref().is_none_or(|v| {
                                v.revision >= 0
                                    && v.rating <= 5
                                    && v.lyric_offset_ms.unsigned_abs() <= 30000
                                    && (!v.hide_episode_titles
                                        || self.family
                                            == Some(LibraryFamily::MixedVideo)
                                            && detail.summary.kind
                                                == "tv.series")
                                    && v.watch_order.as_deref().is_none_or(
                                        |o| {
                                            (self.family
                                                == Some(
                                                    LibraryFamily::MixedVideo,
                                                )
                                                || (self.family
                                                    == Some(
                                                        LibraryFamily::Series,
                                                    )
                                                    && detail.summary.kind
                                                        == "tv.series"))
                                                && anime_order(o)
                                        },
                                    )
                                    && [
                                        v.dialogue.as_deref(),
                                        v.inherited_dialogue.as_deref(),
                                    ]
                                    .into_iter()
                                    .flatten()
                                    .all(|code| {
                                        (self.family
                                            == Some(LibraryFamily::MixedVideo)
                                            || (self.family
                                                == Some(LibraryFamily::Series)
                                                && detail.summary.kind
                                                    == "tv.series"))
                                            && valid_dialogue(code)
                                    })
                            }) && (notes.rooms.is_empty()
                                || self.family == Some(LibraryFamily::Music)
                                    && notes.rooms.len() <= 16
                                    && notes.rooms.iter().all(MusicRoom::valid))
                                && notes
                                    .music
                                    .as_ref()
                                    .is_none_or(|m| m.valid_cues())
                                && notes.valid_lyrics()
                                && (notes.lyrics.is_none()
                                    || self.family
                                        == Some(LibraryFamily::Music))
                                && (notes.music.is_none()
                                    || self.family
                                        == Some(LibraryFamily::Music))
                                && (notes.anime.is_none()
                                    || self.family
                                        == Some(LibraryFamily::MixedVideo)
                                    || (self.family
                                        == Some(LibraryFamily::Series)
                                        && matches!(
                                            detail.summary.kind.as_str(),
                                            "tv.episode" | "tv.series"
                                        )))
                                && notes.markers.len() <= 64
                                && notes
                                    .markers
                                    .iter()
                                    .all(|m| m.start_ms < m.end_ms)
                                && notes.related.len() <= 16
                                && notes.related.iter().all(|r| {
                                    !r.item.0.is_nil()
                                        && r.item != target.item
                                        && !r.title.trim().is_empty()
                                })
                        })
                        && detail.overview.as_ref().is_none_or(|o| {
                            o.valid_for(&detail.summary, &detail.orderings)
                        })
                        && detail.orderings.len() <= 64
                        && detail.orderings.iter().all(|s| {
                            !s.trim().is_empty()
                                && s.len() <= 128
                                && schemes.insert(s)
                        })
                        && detail.credits.len() <= MAX_CREDITS
                        && detail.renditions.len() <= MAX_RENDITIONS
                        && detail.renditions.iter().all(|r| {
                            !r.edition.0.is_nil()
                                && !r.rendition.0.is_nil()
                                && ids.insert(r.rendition)
                                && detail
                                    .summary
                                    .known_kind()
                                    .is_none_or(|k| k.accepts(r.content))
                        })
                        && detail.artwork.iter().all(|a| {
                            a.width > 0
                                && a.height > 0
                                && a.revision > 0
                                && slots.insert(a.slot.code())
                        })
                        && detail.summary.cover_revision
                            == detail
                                .artwork
                                .iter()
                                .find(|a| a.slot == ArtSlot::Cover)
                                .map(|a| a.revision),
                )?;
                CatalogData::Detail(detail.into())
            }
            Subject::Open(request, kind)
            | Subject::Group(PlaylistOpen { request, .. }, kind)
            | Subject::Personal(PersonalOpen { request, .. }, kind)
            | Subject::ProfileTransfer(request, kind) => {
                let transfer =
                    matches!(self.subject, Subject::ProfileTransfer(..));
                let plan: OpenPlan = reply.read()?;
                let m = &plan.manifest;
                ensure(
                    m.kind == *kind
                        && m.target == request.target
                        && m.parts.len() <= MAX_PARTS
                        && m.valid()
                        && request.edition.is_none_or(|e| e == m.edition)
                        && request.rendition.is_none_or(|r| r == m.rendition)
                        && request.outputs.select(
                            *kind,
                            m.content,
                            request.presentation,
                        ) == Some(plan.presentation)
                        && plan.position.as_ref().is_none_or(|p| {
                            p.revision > 0
                                && p.bookmark.target == m.target
                                && p.bookmark.edition == m.edition
                                && p.bookmark.manifest_revision > 0
                        }),
                )?;
                match plan.delivery {
                    Delivery::FilmTicket => ensure(
                        !transfer
                            && kind.family().video_library().is_some()
                            && self.family == Some(kind.family())
                            && plan.lease.is_none()
                            && plan.position.is_none(),
                    )?,
                    Delivery::CatalogResource => {
                        ensure(if transfer {
                            self.profile_file()
                                && self.family == Some(kind.family())
                                && plan.presentation == Presentation::Video
                                && m.parts.len() == 1
                                && m.parts[0].extent == Extent::Whole
                                && m.edition.0 == m.target.item.0
                                && m.rendition.0 == m.parts[0].id.0
                        } else {
                            kind.family().video_library().is_none()
                                || self.family
                                    == Some(LibraryFamily::MixedVideo)
                        })?;
                        ensure(plan.lease.as_ref().is_some_and(|l| {
                            !l.id.is_nil()
                                && l.expires_at.timestamp_millis() > now_ms
                        }))?
                    }
                }
                if matches!(self.subject, Subject::Personal(..)) {
                    ensure(
                        plan.position.is_none()
                            && self.family == Some(LibraryFamily::Music)
                            && plan.delivery == Delivery::CatalogResource
                            && plan.lease.is_some(),
                    )?;
                }
                let group = if let Subject::Group(context, ..) = &self.subject {
                    ensure(
                        plan.position.is_none()
                            && matches!(
                                self.family,
                                Some(
                                    LibraryFamily::Music
                                        | LibraryFamily::MixedVideo
                                )
                            )
                            && plan.delivery == Delivery::CatalogResource
                            && plan
                                .lease
                                .as_ref()
                                .is_some_and(|l| !l.linked_listening)
                            && playlist_file(m).or_else(|| {
                                VideoSelection::from_manifest(m).map(|v| v.file)
                            }) == Some(context.file),
                    )?;
                    true
                } else {
                    false
                };
                CatalogData::Opened(OpenedCatalogItem {
                    playlist_group: group,
                    profile_transfer: transfer,
                    audio_kbps: None,
                    authority: self.authority.clone(),
                    plan,
                })
            }
            Subject::Download(intent) => {
                let permit: OfflinePermit = reply.read()?;
                CatalogData::Download(Box::new(intent.finish(permit, now_ms)?))
            }
            Subject::Sync(report) => {
                let receipt: OfflineReceipt = reply.read()?;
                ensure(
                    receipt.operation_id == report.event.operation_id
                        && receipt.revision.is_none_or(|r| {
                            report.event.expected_revision.checked_add(1)
                                == Some(r)
                        }),
                )?;
                CatalogData::Sync(CatalogSync {
                    operation_id: receipt.operation_id.to_string(),
                    revision: receipt.revision,
                })
            }
            Subject::Position(p, _) => {
                let r: PositionReceipt = reply.read()?;
                ensure(
                    r.operation_id == p.operation_id
                        && p.expected_revision.checked_add(1)
                            == Some(r.revision),
                )?;
                CatalogData::Receipt(CatalogReceipt {
                    operation_id: r.operation_id.to_string(),
                    revision: r.revision,
                })
            }
        };
        Ok(CatalogAnswer {
            data,
            next: next.map(|subject| CatalogCall {
                subject,
                ..self.clone()
            }),
        })
    }
}

fn shelves(
    entries: Vec<CatalogDiscoveryEntry>,
    search: bool,
    recording_shelves: bool,
    families: &[(LibraryId, LibraryFamily)],
) -> Result<Vec<CatalogShelf>, Failure> {
    use LibraryFamily::{MixedVideo, Music};
    const HOME: &[(&str, &str, LibraryFamily)] = &[
        ("listening", "Resume listening", Music),
        ("watching", "Continue anime", MixedVideo),
        ("next", "Up next in anime", MixedVideo),
        ("albums", "Recently added albums", Music),
        ("anime", "Recently added anime", MixedVideo),
        ("songs", "Songs outside albums", Music),
        ("videos", "Recently added music videos", Music),
    ];
    const SEARCH: &[(&str, &str, LibraryFamily)] = &[
        ("music_matches", "Music", Music),
        ("anime_matches", "Anime", MixedVideo),
    ];
    ensure(entries.len() <= DISCOVERY_LIMIT)?;
    let rules = if search { SEARCH } else { HOME };
    let mut rows: Vec<_> = rules
        .iter()
        .map(|(key, label, _)| CatalogShelf {
            key: (*key).into(),
            label: (*label).into(),
            titles: Vec::new(),
            cards: Vec::new(),
        })
        .collect();
    let mut ids = HashSet::new();
    let detailed = entries.first().is_some_and(|r| r.card.is_some());
    for CatalogDiscoveryEntry {
        entry,
        section,
        card,
    } in entries
    {
        let pos = rules
            .iter()
            .position(|(key, _, _)| section == *key)
            .ok_or(Failure::Malformed)?;
        let family = rules[pos].2;
        let target = entry.target;
        ensure(
            families.contains(&(target.library, family))
                && title_ok(&entry, target.library, Some(family))
                && entry.available
                && entry.known_kind().is_some()
                && ids.insert((pos, target.library, target.item))
                && rows[pos].titles.len() < if search { 24 } else { 10 }
                && match section.as_str() {
                    "listening" => entry.kind == "music.recording",
                    "albums" => entry.kind == "music.release",
                    "songs" | "videos" => {
                        recording_shelves
                            && entry.kind == "music.recording"
                            && card.as_ref().is_some_and(|c| {
                                c.video == (section == "videos")
                            })
                    }
                    "anime" => matches!(
                        entry.kind.as_str(),
                        "tv.series" | "film.movie"
                    ),
                    "watching" | "next" => matches!(
                        entry.kind.as_str(),
                        "tv.episode" | "film.movie"
                    ),
                    _ => search,
                },
        )?;
        ensure(detailed == card.is_some())?;
        if let Some(card) = card {
            ensure(card.valid())?;
            rows[pos].cards.push(card);
        }
        rows[pos].titles.push(entry.into());
    }
    rows.retain(|row| !row.titles.is_empty());
    Ok(rows)
}
