use crate::infra::services::api::ApiService;
use ferrex_player_library::messages::LibraryMessage;

use ferrex_core::player_prelude::{LibraryId, SeriesID};
use iced::Task;
use std::sync::Arc;

pub fn handle_fetch_series_bundle(
    api_service: Arc<dyn ApiService>,
    library_id: LibraryId,
    series_id: SeriesID,
) -> Task<LibraryMessage> {
    Task::perform(
        async move {
            crate::domains::library::series::fetch(
                api_service,
                library_id,
                series_id,
            )
            .await
            .map(|bundle| bundle.into_bytes())
        },
        move |result| LibraryMessage::SeriesBundleLoaded {
            library_id,
            series_id,
            result,
        },
    )
}
