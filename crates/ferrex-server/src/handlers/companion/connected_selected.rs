use super::*;

pub(super) fn routes() -> Router<AppState> {
    Router::new().route(
        "/api/v1/companion/connected/commands/{id}/authorize-ordinary-replacement",
        post(authorize_replacement),
    )
}

async fn authorize_replacement(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Extension(corpus): Extension<
        ferrex_core::domain::content_access::AuthorizedCorpus,
    >,
    Path(id): Path<Uuid>,
    Json(request): Json<AuthorizeOrdinaryReplacement>,
) -> Result<OrdinaryReplacementReply> {
    response(
        repo(&s)
            .authorize_connected_ordinary_replacement(
                actor(u, c),
                &corpus,
                id,
                request,
            )
            .await,
        true,
    )
}
