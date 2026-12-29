//! A guest opens the same title through their own catalog, grant and lease.
//! This object never accepts another device's URL, position or preferences.
use super::*;
use ferrex_remote_core::party::PartyTarget;

fn target(
    plan: &OpenedCatalogItem,
    grant: &FeatureGrant,
) -> Option<PartyTarget> {
    let video = plan.video_selection(grant).ok()?;
    Some(PartyTarget {
        item: video.item.parse().ok()?,
        file: video.file.parse().ok()?,
        episode: video.episode,
    })
}

pub(crate) fn party_target(state: &State) -> Option<PartyTarget> {
    let session = state.catalog.pending.as_ref()?;
    session.active.as_ref()?;
    if !plays(state)
        || !session.current(state)
        || session.attempt != state.domains.player.state.playback_attempt
    {
        return None;
    }
    target(&session.plan, &session.grant)
}

pub(crate) struct GuestVideo {
    grant: FeatureGrant,
    connection: CatalogConnection,
    session: CatalogSession,
    detail: CatalogDetail,
    prepared: Arc<Prepared>,
}

pub(crate) async fn guest_video(
    connection: CatalogConnection,
    wanted: PartyTarget,
) -> Option<Arc<GuestVideo>> {
    let grant = connection.grant().ok()?;
    let session = connection.directory().await.ok()?;
    let resolve = session
        .selected_video(
            &wanted.item.to_string(),
            &wanted.file.to_string(),
            wanted.episode,
        )
        .ok()?;
    let CatalogData::Detail(detail) =
        connection.exchange(&resolve).await.ok()?.data
    else {
        return None;
    };
    let open = session.play(&detail, None).ok()?;
    let CatalogData::Opened(plan) = connection.exchange(&open).await.ok()?.data
    else {
        return None;
    };
    if target(&plan, &grant) != Some(wanted) {
        return None;
    }
    let prepared = prepare(connection.clone(), plan).await?;
    if !prepared.playback.video {
        return None;
    }
    Some(Arc::new(GuestVideo {
        grant,
        connection,
        session,
        detail,
        prepared,
    }))
}

pub(crate) fn start_guest(
    state: &mut State,
    authority: ContentTaskAuthority,
    guest: &GuestVideo,
    wanted: PartyTarget,
    at_ms: u64,
) -> Option<Task<DomainMessage>> {
    if !authority.is_current(state)
        || !supported(state)
        || !crate::remote::party::opening(state)
        || !crate::remote::party::watching(state)
        || state.catalog.listening.is_some()
        || state.catalog.downloads.reader.is_some()
        || state.ordinary_playback.starting()
        || !guest.prepared.fresh()
        || target(&guest.prepared.plan, &guest.grant) != Some(wanted)
        || guest
            .prepared
            .playback
            .duration_ms
            .is_some_and(|ms| at_ms >= ms)
        || state.catalog.pending.as_ref().is_some_and(|p| {
            !p.current(state)
                || p.previous.is_some()
                || p.uncertain
                || (p.active.is_some() && party_target(state).is_none())
        })
    {
        return None;
    }
    let player = &state.domains.player.state;
    // Avoid bypassing the ordinary player's final checkpoint on handover.
    if !player.idle() && party_target(state).is_none() {
        return None;
    }
    let surface = surface_for(state, authority, guest)?;
    let mut previous = state.catalog.pending.take();
    let old_surface = state.catalog.surface.replace(surface);
    let update =
        start_output(state, Some(guest.prepared.clone()), Some(at_ms), None);
    let Some(now) = state.catalog.pending.as_mut() else {
        state.catalog.pending = previous;
        state.catalog.surface = old_surface;
        return None;
    };
    let mut tasks = vec![update.task];
    if let Some(mut old) = previous.take() {
        old.active = None;
        tasks.push(old.write(true));
        if !old.settled() {
            now.previous = Some(Box::new(old));
        }
    }
    Some(Task::batch(tasks))
}

fn surface_for(
    state: &State,
    authority: ContentTaskAuthority,
    guest: &GuestVideo,
) -> Option<Surface> {
    let mut surface =
        Surface::new(authority, guest.connection.clone(), guest.grant.clone());
    if !surface.current(state) {
        return None;
    }
    surface.controls = guest.session.controls(&guest.grant).ok()?;
    surface.folders = guest.session.libraries(&guest.grant).ok()?;
    surface.session = Some(guest.session.clone());
    let key = &guest.detail.summary.target;
    for route in [
        CatalogRoute::Titles {
            library: key.library.clone(),
        },
        CatalogRoute::Detail {
            library: key.library.clone(),
            item: key.item.clone(),
        },
    ] {
        surface.nav.push(surface.nav.visit().serial, route)?;
    }
    if !surface.local_video() {
        return None;
    }
    surface.detail = Some(guest.detail.clone());
    surface.replay = true;

    Some(surface)
}

// A fresh resolve and a fresh playback lease are both mandatory even
// when a channel has kept the same alias in its programme for weeks.
pub struct Programme {
    id: ferrex_model::MediaID,
    authority: ContentTaskAuthority,
    video: GuestVideo,
}

impl std::fmt::Debug for Programme {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Programme").finish_non_exhaustive()
    }
}

pub(crate) async fn programme(
    connection: CatalogConnection,
    authority: ContentTaskAuthority,
    id: ferrex_model::MediaID,
) -> Option<Arc<Programme>> {
    use ferrex_model::MediaID;
    let kind = match id {
        MediaID::Movie(_) => "movie",
        MediaID::Episode(_) => "episode",
        _ => return None,
    };
    let grant = connection.grant().ok()?;
    let session = connection.directory().await.ok()?;
    let resolve = session
        .collection_video(kind, &id.as_uuid().to_string())
        .ok()?;
    let CatalogData::Detail(detail) =
        connection.exchange(&resolve).await.ok()?.data
    else {
        return None;
    };
    let open = session.play(&detail, None).ok()?;
    let CatalogData::Opened(plan) = connection.exchange(&open).await.ok()?.data
    else {
        return None;
    };
    let prepared = prepare(connection.clone(), plan).await?;
    if !prepared.playback.video {
        return None;
    }
    Some(Arc::new(Programme {
        id,
        authority,
        video: GuestVideo {
            grant,
            connection,
            session,
            detail,
            prepared,
        },
    }))
}

pub(crate) fn start_programme(
    state: &mut State,
    programme: &Programme,
    ticket: ChannelPlaybackTicket,
) -> Option<Task<DomainMessage>> {
    let guest = &programme.video;
    let player = &state.domains.player.state;
    if !programme.authority.is_current(state)
        || !supported(state)
        || crate::remote::party::active(state)
        || state.catalog.listening.is_some()
        || state.catalog.downloads.reader.is_some()
        || state.ordinary_playback.starting()
        || !guest.prepared.fresh()
        || ticket.media_id != programme.id
        || player
            .accepted_channel_directives
            .contains(&ticket.directive_id)
        || (!player.idle()
            && !matches!(player.playback_context, PlaybackContext::Channel(_)))
        || guest
            .prepared
            .playback
            .duration_ms
            .is_some_and(|ms| ticket.resume_position_ms >= ms)
        || state.catalog.pending.as_ref().is_some_and(|p| {
            !p.current(state) || p.previous.is_some() || p.uncertain
        })
    {
        return None;
    }
    let surface = surface_for(state, programme.authority.clone(), guest)?;
    let mut previous = state.catalog.pending.take();
    let old_surface = state.catalog.surface.replace(surface);
    let update =
        start_output(state, Some(guest.prepared.clone()), None, Some(ticket));
    let Some(now) = state.catalog.pending.as_mut() else {
        state.catalog.pending = previous;
        state.catalog.surface = old_surface;
        return None;
    };
    let mut tasks = vec![update.task];
    if let Some(mut old) = previous.take() {
        old.active = None;
        tasks.push(old.write(true));
        if !old.settled() {
            now.previous = Some(Box::new(old));
        }
    }
    Some(Task::batch(tasks))
}
