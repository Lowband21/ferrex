//! Reliable moves evolve the durable transfer routes; reads never issue permits.
use super::*;
use ferrex_core::domain::content_access::AuthorizedCorpus;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/v1/companion/connected/receivers/{incarnation}/reconcile-previous-executor", post(reconcile_closure))
        .route("/api/v1/companion/connected/separate-starts", post(separate_start))
        .route("/api/v1/companion/connected/receivers/{incarnation}/authority", get(authority))
        .route("/api/v1/companion/connected/receivers/{incarnation}/stopped", post(stopped))
        .route("/api/v1/companion/connected/transfers/{id}/preflight", get(preflight))
        .route("/api/v1/companion/connected/transfers/{id}/restore-source", post(restore))
        .route("/api/v1/companion/connected/transfers/{id}/source-returned", post(source_returned))
        .route("/api/v1/companion/connected/moves", post(submit_move))
        .route("/api/v1/companion/connected/transfers/{id}/destination-ready", post(ready))
        .route("/api/v1/companion/connected/receivers/{incarnation}/executor", post(executor))
        .route("/api/v1/companion/connected/receivers/{incarnation}/close-previous-executor", post(close_previous))
        .route("/api/v1/companion/connected/grants/{grant_id}/session", get(session))
        .route("/api/v1/companion/connected/grants/{grant_id}/playback", get(playback))
        .route("/api/v1/companion/connected/receivers/{incarnation}/playback", get(own_playback))
}

#[derive(Debug, serde::Deserialize)]
struct SessionNegotiation {
    playback_session_version: Option<u16>,
}
fn require_session_projection(
    negotiation: SessionNegotiation,
) -> std::result::Result<(), CompanionError> {
    if negotiation.playback_session_version == Some(PLAYBACK_SESSION_VERSION) {
        Ok(())
    } else {
        Err(CompanionError::Conflict("unsupported_protocol"))
    }
}
async fn playback(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Path(grant_id): Path<Uuid>,
    Query(negotiation): Query<SessionNegotiation>,
) -> Result<SessionPlaybackProjection> {
    if let Err(error) = require_session_projection(negotiation) {
        return response(Err(error), false, "playback.read");
    }
    response(
        repo(&s)
            .connected_session_projection(actor(u, c), &corpus, grant_id)
            .await,
        false,
        "playback.read",
    )
}
async fn own_playback(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Path(incarnation): Path<Uuid>,
    Query(negotiation): Query<SessionNegotiation>,
) -> Result<SessionPlaybackProjection> {
    if let Err(error) = require_session_projection(negotiation) {
        return response(Err(error), false, "playback.own_read");
    }
    response(
        repo(&s)
            .own_connected_session_projection(actor(u, c), &corpus, incarnation)
            .await,
        false,
        "playback.own_read",
    )
}
async fn submit_move(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Json(request): Json<SubmitReliableTransfer>,
) -> Result<TransferReceipt> {
    response(
        repo(&s)
            .submit_reliable_transfer(actor(u, c), &corpus, request)
            .await,
        true,
        "move.submit",
    )
}
async fn ready(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Path(id): Path<Uuid>,
    Json(request): Json<ReadyTransferDestination>,
) -> Result<TransferReceipt> {
    response(
        repo(&s)
            .ready_connected_transfer_destination(
                actor(u, c),
                &corpus,
                id,
                request,
            )
            .await,
        true,
        "move.ready",
    )
}
async fn executor(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Path(incarnation): Path<Uuid>,
    Json(request): Json<RegisterReceiverExecutor>,
) -> Result<RegisterReceiverExecutor> {
    let receiver = actor(u, c);
    let result = repo(&s)
        .register_connected_executor(receiver, incarnation, request)
        .await;
    if result.is_ok() {
        if let Some(run) = s
            .companion_live()
            .receiver_run(receiver.owner_id, incarnation)
        {
            if let Err(error) = repo(&s)
                .bind_connected_executor_live_run(receiver, incarnation, run)
                .await
            {
                return response(Err(error), true, "executor.register");
            }
        }
    }
    response(result, true, "executor.register")
}
async fn close_previous(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Path(incarnation): Path<Uuid>,
    Json(request): Json<ClosePreviousExecutor>,
) -> Result<ExecutorClosureFacts> {
    response(
        repo(&s)
            .close_previous_connected_executor(
                actor(u, c),
                incarnation,
                request,
            )
            .await,
        true,
        "executor.close_previous",
    )
}
async fn session(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Path(grant_id): Path<Uuid>,
) -> Result<Option<PlaybackSession>> {
    response(
        repo(&s)
            .connected_playback_session(actor(u, c), &corpus, grant_id)
            .await,
        false,
        "session.read",
    )
}

async fn restore(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Path(id): Path<Uuid>,
    Json(request): Json<RestoreTransferSource>,
) -> Result<TransferSourceReturnReply> {
    response(
        repo(&s)
            .restore_connected_transfer_source(
                actor(u, c),
                &corpus,
                id,
                request,
            )
            .await,
        true,
        "move.restore_source",
    )
}
async fn source_returned(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Path(id): Path<Uuid>,
    Json(request): Json<ObservedCommand>,
) -> Result<TransferReceipt> {
    response(
        repo(&s)
            .observe_connected_transfer_source_return(
                actor(u, c),
                &corpus,
                id,
                request,
            )
            .await,
        true,
        "move.source_returned",
    )
}

async fn preflight(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Path(id): Path<Uuid>,
) -> Result<TransferPreflightDescriptor> {
    response(
        repo(&s)
            .connected_transfer_preflight(actor(u, c), &corpus, id)
            .await,
        false,
        "move.preflight",
    )
}

async fn authority(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Path(incarnation): Path<Uuid>,
) -> Result<ReceiverPlaybackAuthority> {
    response(
        repo(&s)
            .own_connected_playback_authority(actor(u, c), incarnation)
            .await,
        false,
        "receiver.authority",
    )
}
async fn stopped(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Path(incarnation): Path<Uuid>,
    Json(request): Json<StoppedReceiverPlayback>,
) -> Result<ReceiverPlaybackAuthority> {
    response(
        repo(&s)
            .stop_connected_receiver_playback(actor(u, c), incarnation, request)
            .await,
        true,
        "receiver.stopped",
    )
}

async fn separate_start(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Extension(corpus): Extension<AuthorizedCorpus>,
    Json(request): Json<SubmitSeparatePlayback>,
) -> Result<CommandReceipt> {
    response(
        repo(&s)
            .submit_separate_connected_playback(actor(u, c), &corpus, request)
            .await,
        true,
        "playback.separate_start",
    )
}

async fn reconcile_closure(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Path(incarnation): Path<Uuid>,
    Json(request): Json<ReconcileExecutorClosure>,
) -> Result<ExecutorClosureReconciliation> {
    response(
        repo(&s)
            .reconcile_connected_executor_closure(
                actor(u, c),
                incarnation,
                request,
            )
            .await,
        true,
        "executor.reconcile_closure",
    )
}
