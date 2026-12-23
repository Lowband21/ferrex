//! A response is usable only as a whole. A stale continuation or foreign
//! subject rejects the entire window before any rows reach a native host.
use super::*;
use serde::de::DeserializeOwned;

fn ensure(condition: bool) -> Result<(), Failure> {
    condition.then_some(()).ok_or(Failure::Malformed)
}

fn title_ok(
    s: &Summary,
    library: LibraryId,
    family: Option<LibraryFamily>,
) -> bool {
    s.target.library == library
        && !s.target.item.0.is_nil()
        && !s.kind.trim().is_empty()
        && !s.title.trim().is_empty()
        && s.revision >= 0
        && s.cover_revision.is_none_or(|r| r > 0)
        && s.known_kind()
            .is_none_or(|kind| Some(kind.family()) == family)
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
                        && libraries.len() == expected.len()
                        && access.permitted_library_ids.len() == expected.len()
                        && &access
                            .permitted_library_ids
                            .into_iter()
                            .collect::<HashSet<_>>()
                            == expected
                        && &libraries
                            .iter()
                            .map(|l| l.id)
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
                        (!controls.create || controls.scan)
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
            Subject::Page(p) => {
                let page: Page = reply.read()?;
                let mut ids = HashSet::new();
                ensure(
                    page.library == p.library
                        && page.revision >= 0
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
                    titles: page.entries.into_iter().map(Into::into).collect(),
                })
            }
            Subject::Changes(p) => {
                let changes: Changes = reply.read()?;
                ensure(
                    changes.library == p.library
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
                        next = Some(Subject::Changes(ChangesRequest {
                            after: previous,
                            ..p.clone()
                        }));
                    }
                }
                CatalogData::Changes(CatalogChanges {
                    library: p.library.0.to_string(),
                    head: changes.head,
                    through: changes.through,
                    reset: changes.reset,
                    entries,
                })
            }
            Subject::Children(p) => {
                let children: Children = reply.read()?;
                ensure(
                    children.parent == p.parent
                        && children.revision >= 0
                        && children.entries.len() <= usize::from(p.limit)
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
                                                "episode",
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
                })
            }
            Subject::Detail(target) => {
                let detail: Detail = reply.read()?;
                let mut ids = HashSet::new();
                let mut slots = HashSet::new();
                let mut schemes = HashSet::new();
                ensure(
                    detail.summary.target == *target
                        && title_ok(
                            &detail.summary,
                            target.library,
                            self.family,
                        )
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
            Subject::Open(request, kind) => {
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
                        kind.family().video_library().is_some()
                            && plan.lease.is_none()
                            && plan.position.is_none(),
                    )?,
                    Delivery::CatalogResource => {
                        ensure(kind.family().video_library().is_none())?;
                        ensure(plan.lease.as_ref().is_some_and(|l| {
                            !l.id.is_nil()
                                && l.expires_at.timestamp_millis() > now_ms
                        }))?
                    }
                }
                CatalogData::Opened(OpenedCatalogItem {
                    authority: self.authority.clone(),
                    plan,
                })
            }
            Subject::Position(p) => {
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
