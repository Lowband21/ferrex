//! Metadata hydration is read-only and cannot turn a forecast into a playback permit.
use super::*;
use ferrex_model::Media;
use ferrex_player_api::media_references::{
    ReferenceHydrationRequest, ReferenceHydrationResponse, same_authority,
};
pub(super) fn cached(state: &State, id: &MediaID) -> bool {
    matches!(
        state.domains.ui.state.repo_accessor.get(id),
        Ok(Media::Movie(_) | Media::Episode(_))
    )
}
pub(super) fn fetch(
    state: &State,
    media: MediaID,
) -> Task<Result<ReferenceHydrationResponse, String>> {
    let Some(authority) = state.content_access.clone() else {
        return Task::done(Err("Content access is unavailable.".into()));
    };
    let request = ReferenceHydrationRequest {
        request_id: Uuid::new_v4(),
        authority,
        media_ids: vec![media],
    };
    let read = state.api_service.hydrate_media_references(request.clone());
    Task::perform(
        async move {
            let response = read.await.map_err(|e| e.to_string())?;
            request
                .validate_response(&response)
                .map_err(|e| e.to_string())?;
            Ok(response)
        },
        |result| result,
    )
}
pub(super) fn install(
    state: &mut State,
    response: Result<ReferenceHydrationResponse, String>,
) {
    match response {
        Ok(response)
            if state.content_access.as_ref().is_some_and(|current| {
                same_authority(current, &response.authority)
            }) && response
                .authority
                .is_current(ferrex_player_api::content_access::now()) =>
        {
            for item in response.items {
                if let Some((media, library)) = item.media.zip(item.library_id)
                {
                    if let Err(error) = state
                        .domains
                        .library
                        .state
                        .repo_accessor
                        .upsert(media, &library)
                    {
                        log::warn!(
                            "Channel metadata could not be cached: {error}"
                        );
                    }
                }
            }
        }
        Err(error) => {
            log::warn!("Channel metadata could not be fetched: {error}")
        }
        _ => log::info!("Discarded channel metadata from an old authority"),
    }
}
