use super::*;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/companion/connected/transfer-recoveries",
            post(submit_recovery),
        )
        .route("/api/v1/companion/connected/transfers", post(submit))
        .route("/api/v1/companion/connected/transfers/{id}", get(receipt))
        .route(
            "/api/v1/companion/connected/receivers/{incarnation}/transfers",
            get(events),
        )
        .route(
            "/api/v1/companion/connected/transfers/{id}/delivered",
            post(delivered),
        )
        .route(
            "/api/v1/companion/connected/transfers/{id}/authorize-source",
            post(authorize_source),
        )
        .route(
            "/api/v1/companion/connected/transfers/{id}/source-quiesced",
            post(source_quiesced),
        )
        .route(
            "/api/v1/companion/connected/transfers/{id}/prepare-destination",
            post(prepare_destination),
        )
        .route(
            "/api/v1/companion/connected/transfers/{id}/observed",
            post(observed),
        )
        .route(
            "/api/v1/companion/connected/transfers/{id}/cancel",
            post(cancel),
        )
        .route(
            "/api/v1/companion/connected/transfers/{id}/source-failed",
            post(source_failed),
        )
        .route(
            "/api/v1/companion/connected/transfers/{id}/destination-failed",
            post(destination_failed),
        )
        .route(
            "/api/v1/companion/connected/transfers/{id}/recovery",
            get(recovery),
        )
        .route(
            "/api/v1/companion/connected/transfers/{id}/retire",
            post(retire),
        )
}

async fn submit_recovery(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Extension(corpus): Extension<
        ferrex_core::domain::content_access::AuthorizedCorpus,
    >,
    Json(request): Json<SubmitTransferRecovery>,
) -> Result<CommandReceipt> {
    response(
        repo(&s)
            .submit_connected_transfer_recovery(actor(u, c), &corpus, request)
            .await,
        false,
        "transfer.submit_recovery",
    )
}

async fn cancel(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Extension(corpus): Extension<
        ferrex_core::domain::content_access::AuthorizedCorpus,
    >,
    Path(id): Path<Uuid>,
    Json(request): Json<CancelCommand>,
) -> Result<TransferReceipt> {
    response(
        repo(&s)
            .cancel_connected_transfer(actor(u, c), &corpus, id, request)
            .await,
        true,
        "cancel",
    )
}
async fn source_failed(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Extension(corpus): Extension<
        ferrex_core::domain::content_access::AuthorizedCorpus,
    >,
    Path(id): Path<Uuid>,
    Json(request): Json<ReportFailure>,
) -> Result<TransferReceipt> {
    response(
        repo(&s)
            .fail_connected_transfer_source(actor(u, c), &corpus, id, request)
            .await,
        true,
        "source_failed",
    )
}
async fn destination_failed(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Extension(corpus): Extension<
        ferrex_core::domain::content_access::AuthorizedCorpus,
    >,
    Path(id): Path<Uuid>,
    Json(request): Json<ReportFailure>,
) -> Result<TransferReceipt> {
    response(
        repo(&s)
            .fail_connected_transfer_destination(
                actor(u, c),
                &corpus,
                id,
                request,
            )
            .await,
        true,
        "destination_failed",
    )
}
async fn recovery(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Extension(corpus): Extension<
        ferrex_core::domain::content_access::AuthorizedCorpus,
    >,
    Path(id): Path<Uuid>,
    Query(request): Query<RecoverCommand>,
) -> Result<RetiredTransferFacts> {
    response(
        repo(&s)
            .recover_connected_transfer(actor(u, c), &corpus, id, request)
            .await,
        false,
        "recovery",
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
    Json(request): Json<RetireTransferEndpoint>,
) -> Result<RetiredTransferFacts> {
    response(
        repo(&s)
            .retire_connected_transfer_endpoint(
                actor(u, c),
                &corpus,
                id,
                request,
            )
            .await,
        true,
        "transfer.retire",
    )
}

async fn submit(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Extension(corpus): Extension<
        ferrex_core::domain::content_access::AuthorizedCorpus,
    >,
    Json(request): Json<SubmitTransfer>,
) -> Result<TransferReceipt> {
    response(
        repo(&s)
            .submit_connected_transfer(actor(u, c), &corpus, request)
            .await,
        true,
        "submit",
    )
}
async fn receipt(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Extension(corpus): Extension<
        ferrex_core::domain::content_access::AuthorizedCorpus,
    >,
    Path(id): Path<Uuid>,
) -> Result<TransferReceipt> {
    response(
        repo(&s)
            .connected_transfer_receipt(actor(u, c), &corpus, id)
            .await,
        false,
        "receipt",
    )
}
#[derive(serde::Deserialize)]
struct Cursor {
    #[serde(default)]
    after: u64,
}
async fn events(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Extension(corpus): Extension<
        ferrex_core::domain::content_access::AuthorizedCorpus,
    >,
    Path(incarnation): Path<Uuid>,
    Query(cursor): Query<Cursor>,
) -> Result<TransferEventPage> {
    response(
        repo(&s)
            .connected_transfer_events(
                actor(u, c),
                &corpus,
                incarnation,
                cursor.after,
            )
            .await,
        false,
        "events",
    )
}
async fn delivered(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Path(id): Path<Uuid>,
    Json(request): Json<AcknowledgeDelivery>,
) -> Result<TransferReceipt> {
    response(
        repo(&s)
            .connected_transfer_delivered(actor(u, c), id, request)
            .await,
        true,
        "delivered",
    )
}
async fn authorize_source(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Extension(corpus): Extension<
        ferrex_core::domain::content_access::AuthorizedCorpus,
    >,
    Path(id): Path<Uuid>,
    Json(request): Json<AuthorizeTransferSource>,
) -> Result<TransferReply> {
    response(
        repo(&s)
            .authorize_connected_transfer_source(
                actor(u, c),
                &corpus,
                id,
                request,
            )
            .await,
        true,
        "authorize_source",
    )
}
async fn source_quiesced(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Extension(corpus): Extension<
        ferrex_core::domain::content_access::AuthorizedCorpus,
    >,
    Path(id): Path<Uuid>,
    Json(request): Json<QuiescedTransferSource>,
) -> Result<TransferReceipt> {
    response(
        repo(&s)
            .observe_connected_transfer_source(
                actor(u, c),
                &corpus,
                id,
                request,
            )
            .await,
        true,
        "source_quiesced",
    )
}
async fn prepare_destination(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Extension(corpus): Extension<
        ferrex_core::domain::content_access::AuthorizedCorpus,
    >,
    Path(id): Path<Uuid>,
    Json(request): Json<PrepareTransferDestination>,
) -> Result<TransferReply> {
    response(
        repo(&s)
            .prepare_connected_transfer_destination(
                actor(u, c),
                &corpus,
                id,
                request,
            )
            .await,
        true,
        "prepare_destination",
    )
}
async fn observed(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Extension(corpus): Extension<
        ferrex_core::domain::content_access::AuthorizedCorpus,
    >,
    Path(id): Path<Uuid>,
    Json(request): Json<ObservedCommand>,
) -> Result<TransferReceipt> {
    response(
        repo(&s)
            .observe_connected_transfer_destination(
                actor(u, c),
                &corpus,
                id,
                request,
            )
            .await,
        true,
        "observed",
    )
}
