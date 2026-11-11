//! A bounded, transient Search page, independent of library/member caches.
use super::{
    ArtworkImageCategory, CandidateSelection, ContentTaskAuthority, Entity,
    Variant,
};
use ferrex_core::{
    api::types::search::{
        GlobalSearchCard, GlobalSearchRequest, GlobalSearchResponse,
    },
    domain::content_access::ContentAccessSnapshot,
    player_prelude::MediaOps,
    query::types::SearchField,
};
use ferrex_model::{Media, MediaID};
use futures::future::AbortHandle;
use std::{collections::HashSet, sync::Arc};
use uuid::Uuid;

pub(super) const GROUPS: usize = 20;
const CHOICES: usize = 80;

#[derive(Debug, Clone)]
pub struct Request {
    pub id: Uuid,
    pub generation: Uuid,
    pub visit: Uuid,
    pub entity: Entity,
    pub variant: Variant,
    pub authority: ContentTaskAuthority,
}
#[derive(Debug, Clone)]
pub struct Choice {
    pub title: String,
    pub iid: Uuid,
    pub category: ArtworkImageCategory,
}
#[derive(Debug, Clone)]
pub struct Page {
    pub choices: Vec<Choice>,
    pub more: bool,
}
#[derive(Debug, Clone)]
pub enum Failure {
    Unavailable,
    Invalid,
    NewPolicy,
    Canceled,
}
impl Failure {
    pub fn message(&self) -> &'static str {
        match self {
            Self::NewPolicy => "Access changed. Reconnect to search artwork.",
            Self::Invalid => {
                "Artwork results could not be verified. Try again."
            }
            _ => "Artwork search could not be completed. Try again.",
        }
    }
}
#[derive(Debug)]
pub struct AbortOnDrop(pub AbortHandle);
impl Drop for AbortOnDrop {
    fn drop(&mut self) {
        self.0.abort();
    }
}
#[derive(Debug, Clone, Default)]
pub(super) struct Search {
    pub query: String,
    pub request: Option<Request>,
    pub loading: bool,
    pub choices: Vec<Choice>,
    pub more: bool,
    pub error: Option<String>,
    pub abort: Option<Arc<AbortOnDrop>>,
}
impl Search {
    pub fn cancel(&mut self) {
        if let Some(abort) = self.abort.take() {
            abort.0.abort();
        }
        self.request = None;
        self.loading = false;
        self.choices.clear();
        self.more = false;
        self.error = None;
    }
    pub fn accepts(
        &self,
        token: CandidateSelection,
        visit: Uuid,
        variant: Variant,
    ) -> bool {
        !self.loading
            && self.request.as_ref().is_some_and(|request| {
                request.id == token.request
                    && request.visit == visit
                    && visit == token.visit
                    && request.variant == variant
                    && variant == token.variant
            })
            && self.choices.iter().any(|choice| choice.iid == token.iid)
    }
}
pub(super) fn request(query: &str) -> GlobalSearchRequest {
    let mut request = GlobalSearchRequest::new(query.trim());
    request.fields = vec![SearchField::Title];
    request.page_size = GROUPS;
    request
}
pub(super) fn project(
    page: GlobalSearchResponse,
    grant: &ferrex_player_api::content_access::ContentAccessReceipt,
    variant: Variant,
) -> Result<Page, Failure> {
    if page.policy_revision > grant.policy_revision {
        return Err(Failure::NewPolicy);
    }
    if page.policy_revision != grant.policy_revision
        || !grant.is_current(crate::host_now())
        || page.groups.len() > GROUPS
    {
        return Err(Failure::Invalid);
    }
    let mut choices = Vec::new();
    for group in page.groups {
        if !matches!(
            group.card.media_id,
            MediaID::Movie(_) | MediaID::Series(_)
        ) || group.episodes.len() > 8
            || !group.episodes.is_empty()
                && !matches!(group.card.media_id, MediaID::Series(_))
        {
            return Err(Failure::Invalid);
        }
        let library = group.card.library_id;
        append(&mut choices, group.card, grant, variant, false)?;
        for episode in group.episodes {
            if !matches!(episode.card.media_id, MediaID::Episode(_))
                || episode.card.library_id != library
            {
                return Err(Failure::Invalid);
            }
            append(&mut choices, episode.card, grant, variant, true)?;
        }
    }
    let mut seen = HashSet::new();
    choices.retain(|choice| seen.insert(choice.iid));
    let more = page.next_cursor.is_some() || choices.len() > CHOICES;
    choices.truncate(CHOICES);
    Ok(Page { choices, more })
}
fn append(
    out: &mut Vec<Choice>,
    card: GlobalSearchCard,
    grant: &ContentAccessSnapshot,
    variant: Variant,
    episode: bool,
) -> Result<(), Failure> {
    let (library, poster, backdrop) = match &card.media {
        Media::Movie(m) => (
            m.library_id,
            m.details.primary_poster_iid,
            m.details.primary_backdrop_iid,
        ),
        Media::Series(s) => (
            s.library_id,
            s.details.primary_poster_iid,
            s.details.primary_backdrop_iid,
        ),
        Media::Episode(e) => (e.library_id, e.details.primary_still_iid, None),
        Media::Season(_) => return Err(Failure::Invalid),
    };
    if card.media.media_id() != card.media_id
        || library != card.library_id
        || !grant.permitted_library_ids.contains(&library)
        || poster != card.poster_iid
        || card.title.len() > 32768
    {
        return Err(Failure::Invalid);
    }
    for iid in [poster, backdrop].into_iter().flatten() {
        if iid.is_nil() {
            return Err(Failure::Invalid);
        }
    }
    let images = match variant {
        Variant::Poster if !episode => [poster, None],
        Variant::Backdrop if !episode => [backdrop, None],
        Variant::Thumbnail => [poster, backdrop],
        _ => [None, None],
    };
    for (index, iid) in images.into_iter().enumerate() {
        if let Some(iid) = iid {
            let category = if variant == Variant::Backdrop || index == 1 {
                ArtworkImageCategory::Backdrop
            } else if episode {
                ArtworkImageCategory::Thumbnail
            } else {
                ArtworkImageCategory::Poster
            };
            out.push(Choice {
                title: card.title.clone(),
                iid,
                category,
            });
        }
    }
    Ok(())
}
