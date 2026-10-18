use super::*;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/companion/connected/playback-recoveries", post(submit_playback_recovery))
        .route("/api/v1/companion/connected/commands/{id}/authorize-channel-next", post(authorize_channel_next))
        .route("/api/v1/companion/connected/queue-playback-resumes", post(submit_queue_return_resume))
        .route("/api/v1/companion/connected/queued-playback-recoveries", post(submit_queued_playback_recovery))
        .route("/api/v1/companion/connected/queue-return-resumes", post(submit_queue_return_resume))
        .route("/api/v1/companion/connected/commands/{id}/authorize-channel-source-replacement", post(authorize_channel_source_replacement))
        .route("/api/v1/companion/connected/commands/{id}/selected", get(channel_start_facts))
        .route("/api/v1/companion/connected/commands/{id}/authorize-channel-replacement", post(authorize_channel_replacement))
        .route("/api/v1/companion/connected/channel-recoveries", post(submit_recovery)).route(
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

async fn submit_playback_recovery(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Extension(corpus): Extension<
        ferrex_core::domain::content_access::AuthorizedCorpus,
    >,
    Json(request): Json<SubmitPlaybackRecovery>,
) -> Result<CommandReceipt> {
    response(
        repo(&s)
            .submit_connected_playback_recovery(actor(u, c), &corpus, request)
            .await,
        false,
        "submit_playback_recovery",
    )
}

async fn authorize_channel_next(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Extension(corpus): Extension<
        ferrex_core::domain::content_access::AuthorizedCorpus,
    >,
    Path(id): Path<Uuid>,
    Json(request): Json<AuthorizeChannelNext>,
) -> Result<ChannelStartReply> {
    response(
        repo(&s)
            .authorize_connected_channel_next(actor(u, c), &corpus, id, request)
            .await,
        true,
        "authorize_channel_next",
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
        "authorize_channel_start",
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
        "channel_start_facts",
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
        "authorize_replacement",
    )
}

async fn submit_recovery(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Extension(corpus): Extension<
        ferrex_core::domain::content_access::AuthorizedCorpus,
    >,
    Json(request): Json<SubmitChannelRecovery>,
) -> Result<CommandReceipt> {
    response(
        repo(&s)
            .submit_connected_channel_recovery(actor(u, c), &corpus, request)
            .await,
        false,
        "selected.submit_recovery",
    )
}

async fn authorize_channel_replacement(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Extension(corpus): Extension<
        ferrex_core::domain::content_access::AuthorizedCorpus,
    >,
    Path(id): Path<Uuid>,
    Json(request): Json<AuthorizeOrdinaryReplacement>,
) -> Result<ChannelStartReply> {
    response(
        repo(&s)
            .authorize_connected_channel_replacement(
                actor(u, c),
                &corpus,
                id,
                request,
            )
            .await,
        true,
        "authorize_channel_replacement",
    )
}

async fn authorize_channel_source_replacement(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Extension(corpus): Extension<
        ferrex_core::domain::content_access::AuthorizedCorpus,
    >,
    Path(id): Path<Uuid>,
    Json(request): Json<AuthorizeChannelSourceReplacement>,
) -> Result<ChannelStartReply> {
    response(
        repo(&s)
            .authorize_connected_channel_source_replacement(
                actor(u, c),
                &corpus,
                id,
                request,
            )
            .await,
        true,
        "authorize_channel_source_replacement",
    )
}

async fn submit_queue_return_resume(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Extension(corpus): Extension<
        ferrex_core::domain::content_access::AuthorizedCorpus,
    >,
    Json(request): Json<SubmitQueueReturnResume>,
) -> Result<CommandReceipt> {
    response(
        repo(&s)
            .submit_connected_queue_return_resume(actor(u, c), &corpus, request)
            .await,
        false,
        "submit_queue_return_resume",
    )
}

async fn submit_queued_playback_recovery(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Extension(corpus): Extension<
        ferrex_core::domain::content_access::AuthorizedCorpus,
    >,
    Json(request): Json<SubmitQueuedPlaybackRecovery>,
) -> Result<CommandReceipt> {
    response(
        repo(&s)
            .submit_connected_queued_playback_recovery(
                actor(u, c),
                &corpus,
                request,
            )
            .await,
        false,
        "submit_queued_playback_recovery",
    )
}
