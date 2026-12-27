//! Each screen volunteers independently. Trust the live hub for the roster
//! and clock, and each login's own corpus for access to the resulting reel.
use super::*;
use crate::infra::{
    playback::story::group::{Assembly, GroupReplay, Seat},
    remote::story_device,
};
use ferrex_core::{
    api::types::story::together::{Selection, Shared, Together},
    domain::users::rbac::permissions::{SYNC_CREATE, SYNC_JOIN},
};
use std::collections::BTreeMap;

fn unavailable() -> AppError {
    AppError::not_found("A shared replay is unavailable.")
}

fn role(host: bool) -> &'static str {
    if host { SYNC_CREATE } else { SYNC_JOIN }
}

async fn access(
    state: &AppState,
    account: Uuid,
    roles: &[&str],
) -> AppResult<AuthorizedCorpus> {
    let unit = state.unit_of_work();
    let rights = unit
        .rbac
        .get_user_permissions(account)
        .await
        .map_err(|_| unavailable())?;
    if !rights.allows(MEDIA_STREAM)
        || roles.iter().any(|permission| !rights.allows(permission))
    {
        return Err(unavailable());
    }
    unit.content_access
        .resolve_corpus(account)
        .await
        .map_err(|_| unavailable())
}

pub(super) async fn together(
    State(state): State<AppState>,
    Access {
        corpus,
        viewer,
        device,
        ..
    }: Access,
    Json(request): Json<Together>,
) -> AppResult<Json<ApiResponse<Shared>>> {
    let cache = &state.playbacks().stories;
    if let Together::Leave { id } = &request {
        return cache
            .leave(viewer, *id)
            .map(|v| Json(ApiResponse::success(v)))
            .ok_or_else(unavailable);
    }
    let (key, session) = story_device(&state, viewer.account, viewer.login)
        .await
        .ok_or_else(unavailable)?;
    if Some(session) != device {
        return Err(unavailable());
    }
    let hub = state.context().remote();
    let party = hub.story_party(key).await.ok_or_else(unavailable)?;
    if !party.admits(key, viewer.login) {
        return Err(unavailable());
    }
    check_stop(&state, &corpus, device, party.file_id)?;
    let response = match request {
        Together::Join {
            room,
            revision,
            file_id,
            source_revision,
            position_ms,
            selection,
        } => {
            if room != party.room
                || revision != party.revision
                || file_id != party.file_id
                || party.position_ms.abs_diff(position_ms) > 2000
            {
                return Err(unavailable());
            }
            access(&state, viewer.account, &[role(party.host == key)]).await?;
            let cut = repository(&state)
                .source(&corpus, file_id)
                .await
                .map_err(error)?;
            cut.require(&source_revision).map_err(error)?;
            if party.position_ms > duration(&state, &cut).await? {
                return Err(unavailable());
            }
            let (view, launch) = cache
                .join(
                    party,
                    selection,
                    Seat {
                        viewer,
                        key,
                        revision: source_revision,
                        position_ms,
                    },
                )
                .ok_or_else(unavailable)?;
            if let Some(job) = launch {
                let context = state.clone();
                tokio::spawn(async move {
                    let id = job.id;
                    let stop = job.stop.clone();
                    let replay = tokio::select! {
                        _ = stop.cancelled() => return,
                        result = assemble(&context,job) => result.ok().flatten(),
                    };
                    context.playbacks().stories.finish(id, replay);
                });
            }
            view
        }
        Together::Poll { id } | Together::Ready { id } => {
            let ready = matches!(request, Together::Ready { .. });
            let view = cache
                .poll(viewer, key, &party, id, ready, hub.now_us())
                .ok_or_else(unavailable)?;
            if ready && let Some(replay) = cache.awaiting_start(id) {
                if guard(&state, &replay.assembly, &replay.evidence)
                    .await
                    .is_err()
                {
                    cache.leave(viewer, id);
                    return Err(unavailable());
                }
                cache
                    .start_verified(&replay, hub.now_us())
                    .ok_or_else(unavailable)?
            } else {
                view
            }
        }
        Together::Leave { .. } => return Err(unavailable()),
    };
    Ok(Json(ApiResponse::success(response)))
}

async fn guard(
    state: &AppState,
    job: &Assembly,
    group: &BTreeMap<Uuid, Evidence>,
) -> AppResult<()> {
    if job.stop.is_cancelled() {
        return Err(unavailable());
    }
    let mut viewers: BTreeMap<Uuid, Vec<_>> = BTreeMap::new();
    for seat in job.seats.values() {
        let viewer = seat.viewer;
        let (key, session) = story_device(state, viewer.account, viewer.login)
            .await
            .ok_or_else(unavailable)?;
        if key != seat.key || !job.party.admits(key, viewer.login) {
            return Err(unavailable());
        }
        viewers
            .entry(viewer.account)
            .or_default()
            .push((session, role(job.party.host == key)));
    }
    // Two screens can be signed in as the same viewer. Require both live
    // logins and roles, but resolve their shared media and grants only once.
    for (account, screens) in viewers {
        let roles = screens
            .iter()
            .map(|(_, permission)| *permission)
            .collect::<Vec<_>>();
        let corpus = access(state, account, &roles).await?;
        let proof = group.get(&account).ok_or_else(unavailable)?;
        let ((first, _), others) =
            screens.split_first().ok_or_else(unavailable)?;
        verify(state, &corpus, Some(*first), proof).await?;
        for (device, _) in others {
            for file in proof.files() {
                check_stop(state, &corpus, Some(*device), file)?;
            }
        }
    }
    let key = *job.seats.keys().next().ok_or_else(unavailable)?;
    if job.stop.is_cancelled()
        || state.context().remote().story_party(key).await.as_ref()
            != Some(&job.party)
    {
        return Err(unavailable());
    }
    Ok(())
}

async fn assemble(
    state: &AppState,
    job: Assembly,
) -> AppResult<Option<GroupReplay>> {
    let store = repository(state);
    let file = job.party.file_id;
    let mut at = job.party.position_ms;
    let mut parties = BTreeMap::new();
    for seat in job.seats.values() {
        let corpus = access(
            state,
            seat.viewer.account,
            &[role(job.party.host == seat.key)],
        )
        .await?;
        let cut = store.source(&corpus, file).await.map_err(error)?;
        cut.require(&seat.revision).map_err(error)?;
        at = at.min(seat.position_ms);
        parties.insert(corpus.account_id(), (corpus, cut));
    }
    // Multiple screens may share one viewer. Keep all screens for the vote,
    // but query the intersection once per unique account.
    let viewers = parties
        .values()
        .map(|(auth, cut)| (auth, cut))
        .collect::<Vec<_>>();
    let revision = state.settings_store().revision();
    let (mut played, mut group) = store
        .common(&viewers, at, None, state.settings().get(&subtitles::INDEX))
        .await
        .map_err(error)?;
    dialogue::supply(state, &mut played, None, revision).await?;
    let selection = match job.selection {
        Selection::Callback => Mode::Callback,
        Selection::Recap => Mode::Recap,
    };
    let (played, plan) = tokio::task::spawn_blocking(move || {
        let plan = story::plan(&played.spans, file, at, selection);
        (played, plan)
    })
    .await
    .map_err(|_| busy())?;
    if plan.clips.is_empty() {
        return Ok(None);
    }

    let RenderInput { clips, .. } =
        clips(state, &played, &plan, None)
            .await?
            .ok_or_else(|| error(StoryError::Invalid))?;
    group.insert(
        viewers.first().ok_or_else(unavailable)?.0.account_id(),
        played.evidence,
    );
    let mut files = vec![file];
    files.extend(plan.clips.iter().map(|clip| clip.file));
    for proof in group.values_mut() {
        proof.retain(&files);
    }
    guard(state, &job, &group).await?;
    let bytes = encode(state, &clips, &job.stop).await?;
    guard(state, &job, &group).await?;
    let reel = StoryReel {
        id: job.id,
        bytes: bytes.len() as u64,
        duration_ms: plan.clips.iter().map(|c| c.end_ms - c.start_ms).sum(),
        clips: plan.clips.len() as u16,
        next_offset: None,
        moments: vec![],
    };
    Ok(Some(GroupReplay {
        assembly: job,
        evidence: group,
        reel,
        bytes,
        ranges: Default::default(),
    }))
}

pub(super) async fn read(
    state: &AppState,
    viewer: Viewer,
    id: Uuid,
) -> AppResult<Bytes> {
    let cache = &state.playbacks().stories;
    let replay = cache.shared(viewer, id).ok_or_else(unavailable)?;
    if !replay
        .ranges
        .authorize(async {
            guard(state, &replay.assembly, &replay.evidence)
                .await
                .is_ok()
        })
        .await
    {
        cache.leave(viewer, id);
        return Err(unavailable());
    }
    Ok(cache
        .shared(viewer, id)
        .ok_or_else(unavailable)?
        .bytes
        .clone())
}
