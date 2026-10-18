//! A current receiver can retire its proven old executor, never regrant it.
use super::*;

pub(super) fn routes() -> Router<AppState> {
    Router::new().route(
        "/api/v1/companion/connected/commands/{id}/retire-receiver",
        post(retire),
    )
}
async fn retire(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Extension(corpus): Extension<
        ferrex_core::domain::content_access::AuthorizedCorpus,
    >,
    Path(id): Path<Uuid>,
    Json(request): Json<RetireReceiverCommand>,
) -> Result<RetiredReceiverFacts> {
    response(
        repo(&s)
            .retire_connected_receiver_command(
                actor(u, c),
                &corpus,
                id,
                request,
            )
            .await,
        true,
        "receiver.retire",
    )
}
