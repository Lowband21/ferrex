//! A code identifies a room. Admission separately resolves a fresh corpus
//! and the exact playable movie or episode under the asking user's account.
use crate::infra::app_state::AppState;
use ferrex_core::{
    domain::users::rbac::permissions,
    sync_session::SyncSession,
    types::{EpisodeID, Media, MediaID, MovieID},
};
use ferrex_remote_core::{
    hub::{PartyCheck, PartyGrant},
    party::PartyMedia,
    wire::{DeviceKey, Text},
};
use uuid::Uuid;

#[derive(Debug)]
pub(super) struct Access {
    pub grant: Box<PartyGrant>,
    pub existing: Option<(Uuid, Uuid)>,
}

pub(super) async fn authorize(
    state: &AppState,
    key: DeviceKey,
    check: PartyCheck,
) -> Option<Access> {
    let account = key.account_id;
    let target = check.target;
    let item = target.item;
    let uow = state.unit_of_work();
    let user = uow.users.get_user_by_id(account).await.ok()??;
    if !user.is_active {
        return None;
    }
    let rights = uow.rbac.get_user_permissions(account).await.ok()?;
    let can_host = rights.has_permission(permissions::SYNC_CREATE);
    let can_join = rights.has_permission(permissions::SYNC_JOIN);
    if !rights.has_permission(permissions::MEDIA_STREAM)
        || !(can_host || can_join)
    {
        return None;
    }
    let corpus = uow.content_access.resolve_corpus(account).await.ok()?;
    let id = if target.episode {
        MediaID::Episode(EpisodeID(item))
    } else {
        MediaID::Movie(MovieID(item))
    };
    let (_, reference) = uow
        .media_refs
        .get_media_reference_authorized(&corpus, &id)
        .await
        .ok()??;
    let (title, file, episode) = match reference {
        Media::Movie(m) if m.id.0 == item => {
            (m.title.to_string(), m.file, false)
        }
        Media::Episode(e) if e.id.0 == item => (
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
    if file.id != target.file || episode != target.episode {
        return None;
    }
    let duration_us = file
        .media_file_metadata
        .and_then(|m| m.duration)
        .filter(|d| d.is_finite() && *d > 0.0)
        .map(|s| (s * 1_000_000.0) as u64);
    // Only creation inherits an already running delivery. Joining players
    // issue their own Begin. A missing ordinary binding (e.g. legacy watch
    // setup) never supplies proof of playback or denies media access.
    let existing = if check.creating && can_host {
        state
            .postgres()
            .current_ordinary_delivery_authorized(
                &corpus,
                key.client_device_id,
                id,
            )
            .await
            .ok()
            .flatten()
    } else {
        None
    };
    let grant = Box::new(PartyGrant {
        can_host,
        can_join,
        media: PartyMedia {
            item,
            file: file.id,
            episode,
            duration_us,
            title: Text::new(title.chars().take(256).collect::<String>())
                .ok()?,
        },
        name: Text::new(user.display_name).ok()?,
        member: Uuid::new_v4(),
        room: Uuid::new_v4(),
        code: Text::new(SyncSession::generate_room_code()).ok()?,
    });
    Some(Access { grant, existing })
}
