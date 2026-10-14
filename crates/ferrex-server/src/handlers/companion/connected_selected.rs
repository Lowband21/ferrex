use super::*;

pub(super) fn routes() -> Router<AppState> {
    Router::new().route(
        "/api/v1/companion/connected/commands/{id}/authorize-ordinary-replacement",
        post(authorize_replacement),
    ).route(
        "/api/v1/companion/connected/commands/{id}/authorize-channel-start",
        post(authorize_channel_start),
    ).route(
        "/api/v1/companion/connected/commands/{id}/channel-start",
        get(channel_start_facts),
    )
}

async fn authorize_channel_start(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Extension(corpus): Extension<
        ferrex_core::domain::content_access::AuthorizedCorpus,
    >,
    Path(id): Path<Uuid>,
    Json(request): Json<AuthorizeCommand>,
) -> Result<ChannelStartReply> {
    response(
        repo(&s)
            .authorize_connected_channel_start(
                actor(u, c),
                &corpus,
                id,
                request,
            )
            .await,
        true,
    )
}

async fn channel_start_facts(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Path(id): Path<Uuid>,
) -> Result<ChannelStartReply> {
    response(
        repo(&s)
            .connected_channel_start_facts(actor(u, c), id)
            .await,
        false,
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
