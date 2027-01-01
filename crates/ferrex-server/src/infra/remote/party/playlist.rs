//! A listener gets a channel clock, never another user's listening lease.
use super::*;
use ferrex_core::database::repositories::catalog::PlaylistChange;
use ferrex_remote_core::{
    hub::{ChannelAuthority, ChannelCheck, ChannelGrant, LiveChannel},
    party::{ChannelLink, LiveNavigation, PlaylistLink},
};

pub(super) async fn authorize(
    state: &AppState,
    user: &Viewer,
    check: &PartyCheck,
) -> Look<ChannelGrant> {
    if !crate::infra::config::catalog_features(state.config()).music
        || crate::infra::demo_mode::is_demo_mode(state)
    {
        return Err(No::Refused);
    }
    let PartyLookup::Channel {
        channel,
        action,
        viewers,
        listening: true,
        ..
    } = check.lookup.as_ref()
    else {
        return Err(No::Refused);
    };
    let change = match *action {
        ChannelCheck::Tune { alone: false } if user.can_host => {
            PlaylistChange::Start
        }
        ChannelCheck::Current { occurrence }
            if user.can_join || user.can_host =>
        {
            PlaylistChange::Current(occurrence)
        }
        ChannelCheck::Pick { occurrence, entry }
            if viewers
                .iter()
                .any(|v| v.account == user.corpus.account_id()) =>
        {
            PlaylistChange::Pick(occurrence, entry)
        }
        ChannelCheck::Finished { occurrence }
            if viewers
                .iter()
                .any(|v| v.account == user.corpus.account_id()) =>
        {
            PlaylistChange::Finished(occurrence)
        }
        ChannelCheck::Step { occurrence, step }
            if viewers
                .iter()
                .any(|v| v.account == user.corpus.account_id()) =>
        {
            match step {
                LiveNavigation::Previous => {
                    PlaylistChange::Previous(occurrence)
                }
                LiveNavigation::Next => PlaylistChange::Next(occurrence),
                LiveNavigation::NextTurn => return Err(No::Refused),
            }
        }
        _ => return Err(No::Refused),
    };
    let mut present = Vec::with_capacity(viewers.len());
    for seat in viewers {
        let listener = viewer(state, seat.account).await?;
        if !(if seat.hosting {
            listener.can_host
        } else {
            listener.can_join
        }) {
            return Err(No::Refused);
        }
        present.push(listener.corpus);
    }
    let programme = crate::handlers::catalog::repository(state)
        .playlist_programme(&user.corpus, *channel, change, &present)
        .await?;
    let Some(p) = programme else {
        return Ok(ChannelGrant::Empty);
    };
    let live = LiveChannel {
        link: ChannelLink {
            channel: *channel,
            previous: p.previous,
            next: p.next,
            next_turn: false,
            playlist: Some(PlaylistLink {
                personal_queue: p.personal_queue,
                library: p.target.library.0,
                entry: p.entry,
                rendition: p.rendition.0,
                individual: !p.shared,
                record_listens: p.record_listens,
            }),
        },
        authority: ChannelAuthority::Playlist,
        title: label(p.name)?,
        occurrence: p.occurrence,
        record_history: p.record_listens,
    };
    let media = PartyMedia {
        item: p.target.item.0,
        file: p.file,
        episode: false,
        title: label(p.title)?,
        duration_us: p.duration_ms.and_then(|ms| ms.checked_mul(1000)),
    };
    Ok(ChannelGrant::Programme {
        live: Box::new(live),
        media,
        position_us: p.position_ms.saturating_mul(1000),
    })
}
