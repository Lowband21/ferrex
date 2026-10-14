//! Selected receiver queue facts; no execution or token output.
use super::*;

pub(super) fn routes() -> Router<AppState> {
    Router::new().route(
        "/api/v1/companion/connected/grants/{grant_id}/queue",
        get(read_queue),
    )
}
async fn read_queue(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Path(grant_id): Path<Uuid>,
) -> Result<QueueSnapshot> {
    response(
        repo(&s).read_connected_queue(actor(u, c), grant_id).await,
        false,
    )
}
