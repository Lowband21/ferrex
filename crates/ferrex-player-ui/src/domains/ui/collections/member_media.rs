//! Collection occurrence metadata is resolved by typed identity in the visible
//! window; saved membership never depends on a complete local catalogue.
use super::{collection_summary_for, collections_tab};
use crate::{common::messages::ContentTaskAuthority, state::State};
use ferrex_core::api::types::collections::{
    CollectionId, CollectionMediaScope,
};
use ferrex_model::MediaID;
use ferrex_player_repository::{
    QualifiedMedia, QualifiedMediaQuery, QualifiedMediaRecord,
};
use rkyv::option::ArchivedOption;

/// Sole passive demand seam for entry, mode, scrolling and completion. Keep the
/// proven fallback until the shared summary API is frozen and binding released.
/// This function must never turn a presentation summary into canonical Media.
pub(crate) fn ensure_presentation(
    state: &mut State,
    collection: CollectionId,
) -> iced::Task<crate::common::messages::DomainMessage> {
    super::hydration::start_passive(state, collection)
}

pub(crate) fn resolve(
    state: &State,
    collection: CollectionId,
    media_id: MediaID,
) -> Option<QualifiedMediaRecord> {
    let authority =
        ContentTaskAuthority::capture(state).filter(|a| a.is_current(state))?;
    let grant = authority.snapshot.as_ref()?;
    let expected_library = expected_library(state, collection);
    state
        .domains
        .ui
        .state
        .repo_accessor
        .qualified_media(
            grant,
            None,
            &[QualifiedMediaQuery {
                media_id,
                expected_library,
            }],
        )
        .ok()?
        .records
        .remove(0)
}

pub(crate) fn expected_library(
    state: &State,
    collection: CollectionId,
) -> Option<ferrex_model::LibraryId> {
    collections_tab(state)
        .and_then(|tab| collection_summary_for(tab, collection))
        .and_then(|summary| match summary.media_scope {
            CollectionMediaScope::Library { library_id, .. } => {
                Some(library_id)
            }
            _ => None,
        })
}

pub(crate) fn presentation(
    media: &QualifiedMedia,
) -> (Option<String>, Option<uuid::Uuid>, Option<uuid::Uuid>) {
    fn iid(value: &ArchivedOption<uuid::Uuid>) -> Option<uuid::Uuid> {
        match value {
            ArchivedOption::Some(iid) => Some(*iid),
            ArchivedOption::None => None,
        }
    }
    fn overview(
        value: &ArchivedOption<rkyv::string::ArchivedString>,
    ) -> Option<String> {
        value
            .as_ref()
            .map(|text| text.as_str().chars().take(200).collect())
    }
    match media {
        QualifiedMedia::Movie(m) => (
            overview(&m.get().details.overview),
            iid(&m.get().details.primary_backdrop_iid),
            iid(&m.get().details.primary_poster_iid),
        ),
        QualifiedMedia::Series(m) => (
            overview(&m.get().details.overview),
            iid(&m.get().details.primary_backdrop_iid),
            iid(&m.get().details.primary_poster_iid),
        ),
        QualifiedMedia::Season(_) | QualifiedMedia::Episode(_) => {
            (None, None, None)
        }
    }
}
