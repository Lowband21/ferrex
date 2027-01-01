//! Admission, private catalog reads and each new programme resolve content
//! independently. Only the pure hub knows whether a result is still current.
mod catalog;
mod channels;
mod listed;
mod live;
mod orders;
mod playlist;
mod programme;

use crate::infra::app_state::AppState;
use ferrex_core::{
    domain::{content_access::AuthorizedCorpus, users::rbac::permissions},
    error::MediaError,
    sync_session::SyncSession,
    types::{EpisodeID, Media, MediaID, MovieID},
};
use ferrex_remote_core::{
    hub::{
        ChannelGrant, PartyCheck, PartyGrant, PartyLookup, PartySource,
        PartyViewer,
    },
    party::{PartyMedia, PartyTarget},
    wire::{DeviceKey, Text},
};
use uuid::Uuid;

#[derive(Debug)]
pub(super) struct Access {
    pub grant: Box<PartyGrant>,
    pub transfer: Option<
        ferrex_core::database::repositories::channels::ProgrammeTransfer,
    >,
    /// What this screen already plays of the title, if that belongs to the
    /// party from now on.
    pub existing: Option<(PartyTarget, (Uuid, Uuid))>,
    /// The same for a track, which has a lease: its play, and the lease.
    pub listening: Option<(Uuid, Uuid)>,
}

/// Why there is no answer, or a negative one. Only a refusal takes a seat
/// away. A database that is slow or gone says nothing about a viewer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum No {
    Refused,
    Failed,
}

pub(super) type Look<T> = Result<T, No>;

impl From<MediaError> for No {
    fn from(error: MediaError) -> Self {
        match error {
            MediaError::NotFound(_)
            | MediaError::InvalidMedia(_)
            | MediaError::Conflict(_) => Self::Refused,
            error => {
                // No title, account or device. Errors of the database name
                // none of them either.
                tracing::debug!(%error, "a watch party check failed");
                Self::Failed
            }
        }
    }
}

struct Viewer {
    corpus: AuthorizedCorpus,
    can_host: bool,
    can_join: bool,
    name: Text,
}

async fn viewer(state: &AppState, account: Uuid) -> Look<Viewer> {
    let uow = state.unit_of_work();
    let user = uow.users.get_user_by_id(account).await?;
    let user = user.filter(|u| u.is_active).ok_or(No::Refused)?;
    let rights = uow.rbac.get_user_permissions(account).await?;
    let can_host = rights.allows(permissions::SYNC_CREATE);
    let can_join = rights.allows(permissions::SYNC_JOIN);
    if !rights.allows(permissions::MEDIA_STREAM) {
        return Err(No::Refused);
    }
    Ok(Viewer {
        corpus: uow.content_access.resolve_corpus(account).await?,
        can_host,
        can_join,
        name: Text::new(user.display_name).map_err(|_| No::Refused)?,
    })
}

/// Somebody can change libraries or rights during a look. What it found
/// before and after may not belong together, so it has to begin again.
async fn still_current(
    state: &AppState,
    corpus: &AuthorizedCorpus,
) -> Look<()> {
    let current = state
        .unit_of_work()
        .content_access
        .resolve_corpus(corpus.account_id())
        .await?;
    (current.server_id() == corpus.server_id()
        && current.policy_revision() == corpus.policy_revision()
        && current.corpus_revision() == corpus.corpus_revision())
    .then_some(())
    .ok_or(No::Failed)
}

fn media_id(item: Uuid, episode: bool) -> MediaID {
    if episode {
        MediaID::Episode(EpisodeID(item))
    } else {
        MediaID::Movie(MovieID(item))
    }
}

fn label(title: String) -> Look<Text> {
    Text::new(title.chars().take(256).collect::<String>())
        .map_err(|_| No::Refused)
}

fn playable(reference: Media) -> Option<PartyMedia> {
    let (item, title, file, episode) = match reference {
        Media::Movie(m) => (m.id.0, m.title.to_string(), m.file, false),
        Media::Episode(e) => (
            e.id.0,
            format!(
                "S{:02} E{:02} · {}",
                e.details.season_number,
                e.details.episode_number,
                e.details.name
            ),
            e.file,
            true,
        ),
        _ => return None,
    };
    let duration_us = file
        .media_file_metadata
        .and_then(|m| m.duration)
        .filter(|d| d.is_finite() && *d > 0.0)
        .map(|s| (s * 1_000_000.0) as u64);
    Some(PartyMedia {
        item,
        file: file.id,
        episode,
        duration_us,
        title: label(title).ok()?,
    })
}

async fn resolve(
    state: &AppState,
    corpus: &AuthorizedCorpus,
    id: MediaID,
) -> Look<PartyMedia> {
    let found = state
        .unit_of_work()
        .media_refs
        .get_media_reference_authorized(corpus, &id)
        .await?;
    found
        .and_then(|(_, reference)| playable(reference))
        .filter(|media| media_id(media.item, media.episode) == id)
        .ok_or(No::Refused)
}

async fn exact(
    state: &AppState,
    corpus: &AuthorizedCorpus,
    target: PartyTarget,
) -> Look<PartyMedia> {
    let id = media_id(target.item, target.episode);
    match resolve(state, corpus, id).await {
        Ok(media) if media.target() == target => return Ok(media),
        Ok(_) => return Err(No::Refused),
        Err(No::Failed) => return Err(No::Failed),
        Err(No::Refused) => {}
    }
    if !crate::infra::config::catalog_features(state.config()).anime
        || crate::infra::demo_mode::is_demo_mode(state)
    {
        return Err(No::Refused);
    }
    let selection = ferrex_core::api::types::catalog::VideoSelection {
        item: target.item,
        file: target.file,
        episode: target.episode,
    };
    let manifest = crate::handlers::catalog::repository(state)
        .selected_video(corpus, selection)
        .await?;
    let part = manifest.parts.first().ok_or(No::Refused)?;
    use ferrex_core::api::types::catalog::Extent;
    let duration = match part.extent {
        Extent::Segment { start_ms, end_ms } => Some(end_ms - start_ms),
        Extent::Whole => part.duration_ms,
        Extent::Shared { .. } => return Err(No::Refused),
    };
    // A host who has watched an episode must not reveal its title to a
    // joining viewer who masks spoilers. Each device hydrates its own label.
    Ok(PartyMedia {
        item: selection.item,
        file: selection.file,
        episode: selection.episode,
        duration_us: duration.and_then(|d| d.checked_mul(1000)),
        title: label(
            if selection.episode { "Episode" } else { "Film" }.into(),
        )?,
    })
}

async fn check_viewers(
    state: &AppState,
    requester: &Viewer,
    viewers: &[PartyViewer],
    media: &PartyMedia,
) -> Look<()> {
    // Include disconnected seats in their grace period. Same-account viewers
    // can have different roles and must still satisfy both permission checks.
    for seat in viewers {
        let other;
        let user = if seat.account == requester.corpus.account_id() {
            requester
        } else {
            other = viewer(state, seat.account).await?;
            exact(state, &other.corpus, media.target()).await?;
            &other
        };
        if !(if seat.hosting {
            user.can_host
        } else {
            user.can_join
        }) {
            return Err(No::Refused);
        }
        still_current(state, &user.corpus).await?;
    }
    Ok(())
}

/// What a player has open already. Without an answer it only counts anew.
async fn running(
    state: &AppState,
    corpus: &AuthorizedCorpus,
    key: DeviceKey,
    target: PartyTarget,
    play: Option<Uuid>,
) -> Option<(PartyTarget, (Uuid, Uuid))> {
    let media = media_id(target.item, target.episode);
    let found = state
        .postgres()
        .current_ordinary_delivery_authorized(
            corpus,
            key.client_device_id,
            media,
            play,
        )
        .await;
    Some((target, found.ok()??))
}

pub(super) async fn authorize(
    state: &AppState,
    key: DeviceKey,
    login: Uuid,
    check: &PartyCheck,
) -> Look<Access> {
    let user = viewer(state, key.account_id).await?;
    let found = look(state, key, login, check, &user).await;
    if matches!(found, Err(No::Refused)) {
        // A title also reads as missing while its library changes.
        still_current(state, &user.corpus).await?;
    }
    found
}

async fn look(
    state: &AppState,
    key: DeviceKey,
    login: Uuid,
    check: &PartyCheck,
    user: &Viewer,
) -> Look<Access> {
    if !(user.can_host
        || user.can_join
        || matches!(
            check.lookup.as_ref(),
            PartyLookup::Channel {
                action: ferrex_remote_core::hub::ChannelCheck::Tune { .. },
                ..
            }
        ))
    {
        return Err(No::Refused);
    }
    let corpus = &user.corpus;
    let mut grant = Box::new(PartyGrant {
        live: None,
        can_host: user.can_host,
        can_join: user.can_join,
        media: None,
        channel: None,
        page: None,
        visible: Vec::new(),
        position_us: 0,
        name: user.name.clone(),
        member: Uuid::new_v4(),
        room: Uuid::new_v4(),
        code: Text::new(SyncSession::generate_room_code())
            .map_err(|_| No::Failed)?,
    });
    let mut existing = None;
    let mut listening = None;
    let mut offer = None;
    match check.lookup.as_ref() {
        PartyLookup::Order(action) => {
            orders::authorize(
                state, user, key, action, &mut grant, check.id, &mut offer,
            )
            .await?;
        }
        PartyLookup::Channel { adopting, .. } => {
            let found = match live::authorize(state, key, user, check).await {
                Ok(channel) => channel,
                // A station is no channel. Whether it is one of the two stays
                // open if the first look failed.
                Err(no) => {
                    match playlist::authorize(state, user, check).await {
                        Err(No::Refused) => return Err(no),
                        found => found?,
                    }
                }
            };
            if *adopting
                && let ChannelGrant::Programme { live, media, .. } = &found
            {
                let play = live.occurrence;
                if live.link.playlist.is_some() {
                    let lease = crate::handlers::catalog::repository(state)
                        .playlist_lease(
                            key.account_id,
                            login,
                            live.link.channel,
                            play,
                        )
                        .await;
                    listening = lease.ok().flatten().map(|id| (play, id));
                } else {
                    let target = media.target();
                    existing =
                        running(state, corpus, key, target, Some(play)).await;
                }
            }
            grant.live = Some(found);
        }
        PartyLookup::Admission {
            target,
            adopting,
            queued,
        } => {
            if let Some(target) = target {
                grant.media = Some(exact(state, corpus, *target).await?);
                // Only creation, and a return after a restart, inherit an
                // already running delivery. Every later occurrence opens
                // fresh, ordinary, identified viewings.
                if *adopting {
                    existing = running(state, corpus, key, *target, None).await;
                }
            }
            for &(entry, target) in queued {
                match exact(state, corpus, target).await {
                    Ok(_) => grant.visible.push(entry),
                    Err(No::Refused) => {}
                    Err(No::Failed) => return Err(No::Failed),
                }
            }
        }
        PartyLookup::Catalog { catalog, offset } => {
            grant.page =
                Some(catalog::page(state, corpus, catalog, *offset).await?);
        }
        PartyLookup::Selection { source, viewers } => {
            let media = match *source {
                PartySource::Item(target) => {
                    exact(state, corpus, target).await?
                }
                PartySource::Tune(channel) => {
                    if !viewers.iter().any(|v| v.account == channel.owner) {
                        return Err(No::Refused);
                    }
                    let (item, lineup) = channels::tune(state, channel).await?;
                    grant.channel = Some(lineup);
                    grant.position_us = item.position_us;
                    resolve(state, corpus, media_id(item.item, item.episode))
                        .await?
                }
                PartySource::Next(channel, item) => {
                    // A copied programme never authorizes its own next file.
                    if !viewers.iter().any(|v| v.account == channel.owner) {
                        return Err(No::Refused);
                    }
                    channels::definition(state, channel).await?;
                    grant.position_us = item.position_us;
                    resolve(state, corpus, media_id(item.item, item.episode))
                        .await?
                }
            };
            check_viewers(state, user, viewers, &media).await?;
            grant.media = Some(media);
        }
    }
    still_current(state, corpus).await?;
    // Take the mode lock only after media, membership and login checks.
    // A dropped answer rolls the transfer back.
    let transfer = match offer {
        Some(preview) => Some(preview.prepare(state, user).await?),
        None => None,
    };
    Ok(Access {
        transfer,
        grant,
        existing,
        listening,
    })
}
