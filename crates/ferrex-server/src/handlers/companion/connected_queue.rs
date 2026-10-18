//! Receiver-owned EOF decisions, first load authority and factual queue readback.
use super::*;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/api/v1/companion/connected/grants/{grant_id}/queue",
            get(read_queue),
        )
        .route(
            "/api/v1/companion/connected/grants/{grant_id}/queue/return-target",
            get(read_return_target),
        )
        .route(
            "/api/v1/companion/connected/receivers/{incarnation}/queue/eof",
            post(submit_boundary),
        )
        .route(
            "/api/v1/companion/connected/receivers/{incarnation}/queue",
            get(read_own_queue),
        )
        .route(
            "/api/v1/companion/connected/queue-boundaries/{id}",
            get(boundary_receipt),
        )
        .route(
            "/api/v1/companion/connected/queue-boundaries/{id}/prepare",
            post(prepare_boundary),
        )
        .route(
            "/api/v1/companion/connected/queue-boundaries/{id}/observed",
            post(observe_boundary),
        )
        .route(
            "/api/v1/companion/connected/queue-boundaries/{id}/failed",
            post(fail_boundary),
        )
        .route(
            "/api/v1/companion/connected/queue-boundaries/{id}/retired",
            get(recover_boundary),
        )
        .route(
            "/api/v1/companion/connected/queue-boundaries/{id}/retire",
            post(retire_boundary),
        )
}

async fn read_return_target(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Extension(corpus): Extension<
        ferrex_core::domain::content_access::AuthorizedCorpus,
    >,
    Path(grant_id): Path<Uuid>,
    Query(query): Query<ReadQueueReturnTarget>,
) -> Result<Option<QueueReturnTargetFacts>> {
    response(
        repo(&s)
            .read_connected_queue_return_target(
                actor(u, c),
                &corpus,
                grant_id,
                query,
            )
            .await,
        false,
        "read_return_target",
    )
}

async fn recover_boundary(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Extension(corpus): Extension<
        ferrex_core::domain::content_access::AuthorizedCorpus,
    >,
    Path(id): Path<Uuid>,
    Query(request): Query<RecoverCommand>,
) -> Result<RetiredQueueBoundaryFacts> {
    response(
        repo(&s)
            .recover_connected_queue_boundary(actor(u, c), &corpus, id, request)
            .await,
        false,
        "recover_boundary",
    )
}

async fn retire_boundary(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Extension(corpus): Extension<
        ferrex_core::domain::content_access::AuthorizedCorpus,
    >,
    Path(id): Path<Uuid>,
    Json(request): Json<RetireQueueBoundary>,
) -> Result<RetiredQueueBoundaryFacts> {
    response(
        repo(&s)
            .retire_connected_queue_boundary(actor(u, c), &corpus, id, request)
            .await,
        true,
        "retire_boundary",
    )
}

async fn fail_boundary(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Extension(corpus): Extension<
        ferrex_core::domain::content_access::AuthorizedCorpus,
    >,
    Path(id): Path<Uuid>,
    Json(request): Json<ReportFailure>,
) -> Result<QueueBoundaryReceipt> {
    response(
        repo(&s)
            .fail_connected_queue_boundary(actor(u, c), &corpus, id, request)
            .await,
        true,
        "fail_boundary",
    )
}

async fn read_own_queue(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Path(incarnation): Path<Uuid>,
) -> Result<QueueSnapshot> {
    response(
        repo(&s)
            .read_own_connected_queue(actor(u, c), incarnation)
            .await,
        false,
        "read_own_queue",
    )
}

async fn submit_boundary(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Extension(corpus): Extension<
        ferrex_core::domain::content_access::AuthorizedCorpus,
    >,
    Path(incarnation): Path<Uuid>,
    Json(request): Json<SubmitQueueBoundary>,
) -> Result<QueueBoundaryReply> {
    response(
        repo(&s)
            .submit_connected_queue_boundary(
                actor(u, c),
                &corpus,
                incarnation,
                request,
            )
            .await,
        true,
        "submit_boundary",
    )
}
async fn boundary_receipt(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Path(id): Path<Uuid>,
) -> Result<QueueBoundaryReceipt> {
    response(
        repo(&s)
            .connected_queue_boundary_receipt(actor(u, c), id)
            .await,
        false,
        "boundary_receipt",
    )
}
async fn prepare_boundary(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Extension(corpus): Extension<
        ferrex_core::domain::content_access::AuthorizedCorpus,
    >,
    Path(id): Path<Uuid>,
    Json(request): Json<PrepareQueueBoundary>,
) -> Result<QueueBoundaryReply> {
    response(
        repo(&s)
            .prepare_connected_queue_boundary(actor(u, c), &corpus, id, request)
            .await,
        true,
        "prepare_boundary",
    )
}
async fn observe_boundary(
    State(s): State<AppState>,
    Extension(u): Extension<User>,
    Extension(c): Extension<ValidatedAuthSessionContext>,
    Extension(corpus): Extension<
        ferrex_core::domain::content_access::AuthorizedCorpus,
    >,
    Path(id): Path<Uuid>,
    Json(request): Json<ObservedCommand>,
) -> Result<QueueBoundaryReceipt> {
    response(
        repo(&s)
            .observe_connected_queue_boundary(actor(u, c), &corpus, id, request)
            .await,
        true,
        "observe_boundary",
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
        "read_queue",
    )
}
