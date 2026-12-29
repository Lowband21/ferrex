//! Library-qualified playlist editing and validated page continuations.
use super::*;

/// A saved search over playable titles. Dynamic lists reevaluate at open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogRule {
    /// A playable shelf such as songs, videos, episodes or favorites.
    pub view: String,
    /// Local title, alias or credit search.
    pub query: String,
    /// Zero means any rating.
    pub minimum_rating: u8,
    /// Require a star on this account.
    pub favorites_only: bool,
    /// Hide titles this account has played.
    pub unplayed_only: bool,
}

/// A revision is required on every edit and open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogPlaylist {
    /// Library that owns the list.
    pub library: String,
    /// Stable list identifier.
    pub id: String,
    /// Last observed server revision.
    pub revision: i64,
    /// Display name.
    pub name: String,
    /// Present only on a smart list.
    pub rule: Option<CatalogRule>,
    /// Imported lists are managed by the scanner.
    pub imported: bool,
}

/// A row can occur more than once, with its own persistent identifier.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogListEntry {
    /// An occurrence, distinct from the music or video identifier.
    pub id: String,
    /// Current title, art and availability.
    pub title: CatalogTitle,
}

/// A page in the directory, one list, or a mutation acknowledgement.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CatalogPlaylists {
    /// The authorized library.
    pub library: String,
    /// One header per visible list, or one updated header after an edit.
    pub lists: Vec<CatalogPlaylist>,
    /// Populated on read.
    pub entries: Vec<CatalogListEntry>,
}

/// The client only submits verified, single-library targets.
#[derive(Clone, Debug)]
pub enum CatalogListAction {
    /// List all visible playlists.
    Index,
    /// Read one list.
    Read {
        /// Last observed list.
        list: CatalogPlaylist,
    },
    /// Create a fixed list or a smart rule.
    Create {
        /// Display name.
        name: String,
        /// Initial ordered contents.
        items: Vec<CatalogTarget>,
        /// Optional rule, mutually exclusive with initial contents.
        rule: Option<CatalogRule>,
    },
    /// Change the name.
    Rename {
        /// Last observed list.
        list: CatalogPlaylist,
        /// Replacement display name.
        name: String,
    },
    /// Append titles, preserving duplicates.
    Append {
        /// Last observed list.
        list: CatalogPlaylist,
        /// Added occurrences.
        items: Vec<CatalogTarget>,
    },
    /// Move an entry before another one or to the end.
    Move {
        /// Last observed list.
        list: CatalogPlaylist,
        /// Entry to move.
        entry: String,
        /// Anchor, if any.
        before: Option<String>,
    },
    /// Forget one occurrence.
    Remove {
        /// Last observed list.
        list: CatalogPlaylist,
        /// Entry to remove.
        entry: String,
    },
    /// Forget one list without modifying any files.
    Delete {
        /// Last observed list.
        list: CatalogPlaylist,
    },
}

impl CatalogSession {
    /// Create a scoped playlist request.
    pub fn playlists(
        &self,
        library: &str,
        action: CatalogListAction,
    ) -> Result<CatalogCall, Refusal> {
        let library = LibraryId(id(library)?);
        let key = |list: CatalogPlaylist, edit: bool| {
            if id(&list.library)? != library.0 || edit && list.imported {
                return Err(Refusal::Invalid);
            }
            Ok(PlaylistKey {
                id: id(&list.id)?,
                revision: list.revision,
            })
        };
        let contents = |targets: Vec<CatalogTarget>| {
            targets
                .iter()
                .map(|t| {
                    let item = t.reference()?;
                    (item.library == library)
                        .then_some(item.item)
                        .ok_or(Refusal::Invalid)
                })
                .collect::<Result<Vec<_>, Refusal>>()
        };
        use CatalogListAction as A;
        let action = match action {
            A::Index => PlaylistAction::Index { after: None },
            A::Read { list } => PlaylistAction::Read {
                list: key(list, false)?,
                cursor: None,
            },
            A::Create { name, items, rule } => PlaylistAction::Create {
                name,
                items: contents(items)?,
                rule: rule.map(|r| PlaylistRule {
                    filter: CatalogFilter {
                        view: r.view,
                        query: r.query.trim().to_owned(),
                    },
                    minimum_rating: r.minimum_rating,
                    favorites_only: r.favorites_only,
                    unplayed_only: r.unplayed_only,
                }),
            },
            A::Append { list, items } => PlaylistAction::Append {
                list: key(list, true)?,
                items: contents(items)?,
            },
            A::Rename { list, name } => PlaylistAction::Rename {
                list: key(list, true)?,
                name,
            },
            A::Move {
                list,
                entry,
                before,
            } => PlaylistAction::Move {
                list: key(list, true)?,
                entry: id(&entry)?,
                before: before.as_deref().map(id).transpose()?,
            },
            A::Remove { list, entry } => PlaylistAction::Remove {
                list: key(list, true)?,
                entry: id(&entry)?,
            },
            A::Delete { list } => PlaylistAction::Delete {
                list: key(list, true)?,
            },
        };
        if !action.valid() {
            return Err(Refusal::Invalid);
        }
        let call = self.call(library, Subject::Playlists(library, action))?;
        if !matches!(
            call.family,
            Some(LibraryFamily::Music | LibraryFamily::MixedVideo)
        ) {
            return Err(Refusal::Unsupported);
        }
        Ok(call)
    }
}

impl CatalogCall {
    pub(super) fn decode_playlists(
        &self,
        library: LibraryId,
        action: &PlaylistAction,
        page: PlaylistPage,
    ) -> Result<(CatalogPlaylists, Option<Subject>), Failure> {
        use decode::{ensure, title_ok};
        let mut keys = HashSet::new();
        let limit = usize::from(PAGE_LIMIT);
        ensure(
            page.library == library
                && page.lists.len() <= limit
                && page.entries.len() <= limit,
        )?;
        for row in &page.lists {
            ensure(
                !row.key.id.is_nil()
                    && row.key.revision > 0
                    && keys.insert(row.key.id)
                    && !row.name.trim().is_empty()
                    && row.name.len() <= 256
                    && !row.name.chars().any(char::is_control)
                    && row
                        .rule
                        .as_ref()
                        .is_none_or(|r| !row.imported && r.valid()),
            )?;
        }
        keys.clear();
        for row in &page.entries {
            ensure(
                !row.id.is_nil()
                    && keys.insert(row.id)
                    && title_ok(&row.title, library, self.family)
                    && matches!(
                        row.title.kind.as_str(),
                        "music.recording" | "film.movie" | "tv.episode"
                    ),
            )?;
        }
        let mut next = None;
        let mut more =
            |action| next = Some(Subject::Playlists(library, action));
        match action {
            PlaylistAction::Index { after } => {
                ensure(
                    page.entries.is_empty()
                        && page
                            .lists
                            .windows(2)
                            .all(|w| w[0].key.id < w[1].key.id)
                        && after.is_none_or(|a| {
                            page.lists.iter().all(|l| l.key.id > a)
                        }),
                )?;
                if let Some(c) = page.next {
                    ensure(
                        page.lists.len() == limit
                            && page
                                .lists
                                .last()
                                .is_some_and(|p| p.key.id == c.after),
                    )?;
                    more(PlaylistAction::Index {
                        after: Some(c.after),
                    });
                }
            }
            PlaylistAction::Read { list, cursor } => {
                ensure(
                    page.lists.len() == 1
                        && page.lists[0].key == *list
                        && cursor.as_ref().is_none_or(|c| {
                            !keys.contains(&c.after) && !page.entries.is_empty()
                        }),
                )?;
                if let Some(c) = page.next {
                    ensure(
                        c.revision >= 0
                            && c.viewer >= 0
                            && page.entries.len() == limit
                            && page
                                .entries
                                .last()
                                .is_some_and(|p| p.id == c.after)
                            && cursor.as_ref().is_none_or(|was| {
                                was.viewer == c.viewer
                                    && was.revision == c.revision
                            }),
                    )?;
                    more(PlaylistAction::Read {
                        list: list.clone(),
                        cursor: Some(c),
                    });
                }
            }
            PlaylistAction::Delete { .. } => {
                ensure(
                    page.lists.is_empty()
                        && page.entries.is_empty()
                        && page.next.is_none(),
                )?;
            }
            _ => {
                ensure(
                    page.lists.len() == 1
                        && page.entries.is_empty()
                        && page.next.is_none(),
                )?;
                let row = &page.lists[0];
                ensure(
                    !row.imported
                        && action.key().map_or(row.key.revision == 1, |k| {
                            row.key.id == k.id
                                && row.key.revision == k.revision + 1
                        }),
                )?;
                if let PlaylistAction::Create { name, rule, .. } = action {
                    ensure(row.name == name.trim() && &row.rule == rule)?;
                }
                if let PlaylistAction::Rename { name, .. } = action {
                    ensure(row.name == name.trim())?;
                }
            }
        }
        Ok((
            CatalogPlaylists {
                library: library.0.to_string(),
                lists: page
                    .lists
                    .into_iter()
                    .map(|p| CatalogPlaylist {
                        library: library.0.to_string(),
                        id: p.key.id.to_string(),
                        revision: p.key.revision,
                        name: p.name,
                        imported: p.imported,
                        rule: p.rule.map(|r| CatalogRule {
                            view: r.filter.view,
                            query: r.filter.query,
                            minimum_rating: r.minimum_rating,
                            favorites_only: r.favorites_only,
                            unplayed_only: r.unplayed_only,
                        }),
                    })
                    .collect(),
                entries: page
                    .entries
                    .into_iter()
                    .map(|e| CatalogListEntry {
                        id: e.id.to_string(),
                        title: e.title.into(),
                    })
                    .collect(),
            },
            next,
        ))
    }
}
