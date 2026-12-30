//! Admission, private catalog reads and each new programme resolve content
//! independently. Only the pure hub knows whether a result is still current.
mod catalog;
mod channels;
mod live;
mod playlist;

use crate::infra::app_state::AppState;
use ferrex_core::{
    domain::{content_access::AuthorizedCorpus, users::rbac::permissions},
    sync_session::SyncSession,
    types::{EpisodeID, Media, MediaID, MovieID},
};
use ferrex_remote_core::{
    hub::{PartyCheck, PartyGrant, PartyLookup, PartySource, PartyViewer},
    party::{PartyMedia, PartyTarget},
    wire::{DeviceKey, Text},
};
use uuid::Uuid;

#[derive(Debug)]
pub(super) struct Access {
    pub grant: Box<PartyGrant>,
    pub existing: Option<(Uuid, Uuid)>,
}

struct Viewer {
    corpus: AuthorizedCorpus,
    can_host: bool,
    can_join: bool,
    name: Text,
}

async fn viewer(state: &AppState, account: Uuid) -> Option<Viewer> {
    let uow = state.unit_of_work();
    let user = uow.users.get_user_by_id(account).await.ok()??;
    if !user.is_active {
        return None;
    }
    let rights = uow.rbac.get_user_permissions(account).await.ok()?;
    let can_host = rights.allows(permissions::SYNC_CREATE);
    let can_join = rights.allows(permissions::SYNC_JOIN);
    if !rights.allows(permissions::MEDIA_STREAM) {
        return None;
    }
    Some(Viewer {
        corpus: uow.content_access.resolve_corpus(account).await.ok()?,
        can_host,
        can_join,
        name: Text::new(user.display_name).ok()?,
    })
}

async fn still_current(
    state: &AppState,
    corpus: &AuthorizedCorpus,
) -> Option<()> {
    let current = state
        .unit_of_work()
        .content_access
        .resolve_corpus(corpus.account_id())
        .await
        .ok()?;
    (current.server_id() == corpus.server_id()
        && current.policy_revision() == corpus.policy_revision()
        && current.corpus_revision() == corpus.corpus_revision())
    .then_some(())
}

fn media_id(item: Uuid, episode: bool) -> MediaID {
    if episode {
        MediaID::Episode(EpisodeID(item))
    } else {
        MediaID::Movie(MovieID(item))
    }
}

fn label(title: String) -> Option<Text> {
    Text::new(title.chars().take(256).collect::<String>()).ok()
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
        title: label(title)?,
    })
}

async fn resolve(
    state: &AppState,
    corpus: &AuthorizedCorpus,
    id: MediaID,
) -> Option<PartyMedia> {
    let (_, reference) = state
        .unit_of_work()
        .media_refs
        .get_media_reference_authorized(corpus, &id)
        .await
        .ok()??;
    let media = playable(reference)?;
    (media_id(media.item, media.episode) == id).then_some(media)
}

async fn exact(
    state: &AppState,
    corpus: &AuthorizedCorpus,
    target: PartyTarget,
) -> Option<PartyMedia> {
    if let Some(media) =
        resolve(state, corpus, media_id(target.item, target.episode)).await
    {
        return (media.target() == target).then_some(media);
    }
    if !crate::infra::config::catalog_features(state.config()).anime
        || crate::infra::demo_mode::is_demo_mode(state)
    {
        return None;
    }
    let selection = ferrex_core::api::types::catalog::VideoSelection {
        item: target.item,
        file: target.file,
        episode: target.episode,
    };
    let manifest = crate::handlers::catalog::repository(state)
        .selected_video(corpus, selection)
        .await
        .ok()?;
    let part = manifest.parts.first()?;
    use ferrex_core::api::types::catalog::Extent;
    let duration = match part.extent {
        Extent::Segment { start_ms, end_ms } => Some(end_ms - start_ms),
        Extent::Whole => part.duration_ms,
        Extent::Shared { .. } => return None,
    };
    // A host who has watched an episode must not reveal its title to a
    // joining viewer who masks spoilers. Each device hydrates its own label.
    Some(PartyMedia {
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
) -> Option<()> {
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
            return None;
        }
        still_current(state, &user.corpus).await?;
    }
    Some(())
}

pub(super) async fn authorize(
    state: &AppState,
    key: DeviceKey,
    check: &PartyCheck,
) -> Option<Access> {
    let user = viewer(state, key.account_id).await?;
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
        return None;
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
        code: Text::new(SyncSession::generate_room_code()).ok()?,
    });
    let mut existing = None;
    match check.lookup.as_ref() {
        PartyLookup::Channel { .. } => {
            grant.live =
                Some(match live::authorize(state, key, &user, check).await {
                    Some(channel) => channel,
                    None => playlist::authorize(state, &user, check).await?,
                });
        }
        PartyLookup::Admission {
            target,
            creating,
            queued,
        } => {
            if let Some(target) = target {
                grant.media = Some(exact(state, corpus, *target).await?);
                // Only creation inherits an already running delivery. Every
                // later occurrence opens fresh, ordinary, identified viewings.
                if *creating && user.can_host {
                    existing = state
                        .postgres()
                        .current_ordinary_delivery_authorized(
                            corpus,
                            key.client_device_id,
                            media_id(target.item, target.episode),
                        )
                        .await
                        .ok()
                        .flatten();
                }
            }
            for &(entry, target) in queued {
                if exact(state, corpus, target).await.is_some() {
                    grant.visible.push(entry);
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
                        return None;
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
                        return None;
                    }
                    channels::definition(state, channel).await?;
                    grant.position_us = item.position_us;
                    resolve(state, corpus, media_id(item.item, item.episode))
                        .await?
                }
            };
            check_viewers(state, &user, viewers, &media).await?;
            grant.media = Some(media);
        }
    }
    still_current(state, corpus).await?;
    Some(Access { grant, existing })
}
