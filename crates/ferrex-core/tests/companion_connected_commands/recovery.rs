//! Only included by the command fixture; real Full refresh, disposable accounts.
use super::*;
use ferrex_core::domain::users::auth::{
    AuthCrypto,
    domain::{
        services::create_authentication_service, value_objects::RefreshToken,
    },
};
use std::sync::Arc;

#[path = "retired_selected.rs"]
mod retired_selected;
#[path = "retirement.rs"]
mod retirement;

pub(super) fn crypto() -> Result<Arc<AuthCrypto>> {
    Ok(Arc::new(AuthCrypto::new(
        "connected-fixture-pepper",
        "connected-fixture-key",
    )?))
}
pub(super) async fn refresh_token(
    pool: &PgPool,
    c: &AuthCrypto,
    actor: CompanionActor,
) -> Result<RefreshToken> {
    // The real auth device repository joins credentials; Companion's narrower
    // fixture did not need that row. No password flow is used in this check.
    sqlx::query("INSERT INTO user_credentials(user_id,password_hash) VALUES($1,$2) ON CONFLICT(user_id) DO NOTHING")
        .bind(actor.owner_id).bind(c.hash_password("DisposableConnectedFixture1!")?).execute(pool).await?;
    let token = RefreshToken::generate(Duration::days(30))?;
    sqlx::query("INSERT INTO auth_refresh_tokens(token_hash,user_id,device_session_id,session_id,issued_at,expires_at,family_id,generation,origin_scope) SELECT $1,user_id,device_session_id,id,$3,$4,$5,1,'full' FROM auth_sessions WHERE id=$2")
        .bind(c.hash_token(token.as_str())).bind(actor.auth_session_id)
        .bind(token.issued_at()).bind(token.expires_at()).bind(token.family_id()).execute(pool).await?;
    Ok(token)
}
pub(super) async fn rotate(
    pool: &PgPool,
    c: Arc<AuthCrypto>,
    token: &RefreshToken,
) -> Result<CompanionActor> {
    let bundle = create_authentication_service(pool.clone(), c)
        .refresh_session(token.as_str())
        .await?;
    Ok(CompanionActor {
        owner_id: bundle.user_id,
        auth_session_id: bundle.session_record_id,
    })
}
fn locator(actor: CompanionActor) -> RecoverCommand {
    RecoverCommand {
        original_auth_session_id: actor.auth_session_id,
    }
}
async fn recover(
    f: &Fixture,
    actor: CompanionActor,
    id: Uuid,
    original: CompanionActor,
) -> std::result::Result<RetiredCommandFacts, CompanionError> {
    f.repo
        .recover_connected_command(actor, &f.corpus, id, locator(original))
        .await
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_recovery_actual_full_rotation_is_factual_and_routes_stay_strict(
    pool: PgPool,
) -> Result<()> {
    let f = fixture(&pool).await?;
    let c = crypto()?;
    let controller_token = refresh_token(&pool, &c, f.controller).await?;
    let receiver_token = refresh_token(&pool, &c, f.receiver).await?;
    let request = command(&f, Action::Pause);
    f.repo
        .submit_connected_command(f.controller, &f.corpus, request.clone())
        .await?;
    let permit = authorize(&f, &request).await?;
    let before: (serde_json::Value, i64) = sqlx::query_as("SELECT document,(SELECT sequence FROM companion_connected_sequences WHERE owner_id=$1) FROM companion_connected_operations WHERE owner_id=$1 AND id=$2")
        .bind(f.owner).bind(request.operation_id).fetch_one(&pool).await?;
    let renewed_controller =
        rotate(&pool, c.clone(), &controller_token).await?;
    assert_ne!(
        renewed_controller.auth_session_id,
        f.controller.auth_session_id
    );
    let facts =
        recover(&f, renewed_controller, request.operation_id, f.controller)
            .await?;
    assert_eq!(facts.endpoint, RecoveredEndpoint::Controller);
    assert!(
        facts.authority_retired
            && facts.requires_fresh_selection
            && facts.effect_unknown
    );
    assert_eq!(facts.last_receipt.execution, Execution::Authorized);
    assert_eq!(facts.last_receipt.execution_id, Some(permit.execution_id));
    assert!(matches!(
        f.repo
            .connected_command_receipt(renewed_controller, request.operation_id)
            .await,
        Err(CompanionError::NotFound)
    ));
    assert!(
        f.repo
            .read_connected_state(renewed_controller, f.grant.grant_id)
            .await
            .is_err()
    );
    assert!(
        f.repo
            .cancel_connected_command(
                renewed_controller,
                request.operation_id,
                CancelCommand {
                    expected_sequence: facts.last_receipt.sequence
                }
            )
            .await
            .is_err()
    );
    // The still-valid original receiver cannot receive another permit after the
    // controller replacement, even though factual recovery is available.
    assert!(
        f.repo
            .authorize_connected_command(
                f.receiver,
                &f.corpus,
                request.operation_id,
                AuthorizeCommand {
                    payload_digest: "0".repeat(64),
                    snapshot: f.snapshot.clone()
                }
            )
            .await
            .is_err()
    );
    let renewed_receiver = rotate(&pool, c, &receiver_token).await?;
    let receiver_facts =
        recover(&f, renewed_receiver, request.operation_id, f.receiver).await?;
    assert_eq!(receiver_facts.endpoint, RecoveredEndpoint::Receiver);
    assert!(receiver_facts.effect_unknown);
    assert!(
        f.repo
            .observe_connected_command(
                renewed_receiver,
                &f.corpus,
                request.operation_id,
                observed(&f, &permit)
            )
            .await
            .is_err()
    );
    assert!(
        f.repo
            .connected_command_delivered(
                renewed_receiver,
                request.operation_id,
                AcknowledgeDelivery {
                    payload_digest: "0".repeat(64)
                }
            )
            .await
            .is_err()
    );
    assert!(
        f.repo
            .connected_command_events(renewed_receiver, f.incarnation, 0)
            .await
            .is_err()
    );
    // Check immediately after GETs in the separate proof below: effect-route
    // failures may legitimately reconcile old command lifecycle facts.
    let current: serde_json::Value = sqlx::query_scalar("SELECT document FROM companion_connected_operations WHERE owner_id=$1 AND id=$2")
        .bind(f.owner).bind(request.operation_id).fetch_one(&pool).await?;
    assert_eq!(before.0, current);
    let sequence: i64 = sqlx::query_scalar(
        "SELECT sequence FROM companion_connected_sequences WHERE owner_id=$1",
    )
    .bind(f.owner)
    .fetch_one(&pool)
    .await?;
    assert_eq!(before.1, sequence);
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_recovery_denies_family_account_device_client_origin_and_access_changes(
    pool: PgPool,
) -> Result<()> {
    let f = fixture(&pool).await?;
    let c = crypto()?;
    let token = refresh_token(&pool, &c, f.controller).await?;
    let request = command(&f, Action::Pause);
    f.repo
        .submit_connected_command(f.controller, &f.corpus, request.clone())
        .await?;
    // A currently valid original authority is not a replacement.
    assert!(
        recover(&f, f.controller, request.operation_id, f.controller)
            .await
            .is_err()
    );
    let renewed = rotate(&pool, c, &token).await?;
    assert!(
        recover(&f, renewed, request.operation_id, f.controller)
            .await
            .is_ok()
    );
    assert!(
        recover(&f, renewed, request.operation_id, f.receiver)
            .await
            .is_err()
    );
    assert!(
        recover(&f, f.sibling, request.operation_id, f.controller)
            .await
            .is_err()
    );
    let other_owner = Uuid::now_v7();
    sqlx::query("INSERT INTO users(id,username,display_name) VALUES($1,$2,'Recovery other account')")
        .bind(other_owner).bind(format!("recovery-{other_owner}")).execute(&pool).await?;
    let other = actor(&pool, other_owner).await?;
    assert!(
        recover(&f, other, request.operation_id, f.controller)
            .await
            .is_err()
    );
    let client: serde_json::Value = sqlx::query_scalar("SELECT metadata FROM auth_device_sessions WHERE id=(SELECT device_session_id FROM auth_sessions WHERE id=$1)")
        .bind(renewed.auth_session_id).fetch_one(&pool).await?;
    sqlx::query("UPDATE auth_device_sessions SET metadata=jsonb_set(metadata,'{device_id}',to_jsonb($2::text)) WHERE id=(SELECT device_session_id FROM auth_sessions WHERE id=$1)")
        .bind(renewed.auth_session_id).bind(Uuid::now_v7().to_string()).execute(&pool).await?;
    assert!(
        recover(&f, renewed, request.operation_id, f.controller)
            .await
            .is_err()
    );
    sqlx::query("UPDATE auth_device_sessions SET metadata=$2 WHERE id=(SELECT device_session_id FROM auth_sessions WHERE id=$1)")
        .bind(renewed.auth_session_id).bind(client).execute(&pool).await?;
    // Same device/account, but an unrelated login family is still insufficient.
    sqlx::query(
        "UPDATE auth_refresh_tokens SET family_id=$2 WHERE session_id=$1",
    )
    .bind(renewed.auth_session_id)
    .bind(Uuid::now_v7())
    .execute(&pool)
    .await?;
    assert!(
        recover(&f, renewed, request.operation_id, f.controller)
            .await
            .is_err()
    );
    sqlx::query(
        "UPDATE auth_refresh_tokens SET family_id=$2 WHERE session_id=$1",
    )
    .bind(renewed.auth_session_id)
    .bind(token.family_id())
    .execute(&pool)
    .await?;
    sqlx::query("UPDATE auth_refresh_tokens SET origin_scope='playback' WHERE session_id=$1")
        .bind(renewed.auth_session_id).execute(&pool).await?;
    assert!(
        recover(&f, renewed, request.operation_id, f.controller)
            .await
            .is_err()
    );
    sqlx::query("UPDATE auth_refresh_tokens SET origin_scope='full' WHERE session_id=$1")
        .bind(renewed.auth_session_id).execute(&pool).await?;
    let original_server = f.corpus.server_id();
    sqlx::query("UPDATE content_access_server SET server_id=$1")
        .bind(Uuid::now_v7())
        .execute(&pool)
        .await?;
    let changed_corpus = PostgresContentAccessRepository::new(pool.clone())
        .resolve_corpus(f.owner)
        .await?;
    assert!(
        f.repo
            .recover_connected_command(
                renewed,
                &changed_corpus,
                request.operation_id,
                locator(f.controller)
            )
            .await
            .is_err()
    );
    sqlx::query("UPDATE content_access_server SET server_id=$1")
        .bind(original_server)
        .execute(&pool)
        .await?;
    sqlx::query("UPDATE account_content_policies SET all_libraries=false,revision=revision+1 WHERE account_id=$1").bind(f.owner).execute(&pool).await?;
    let denied_corpus = PostgresContentAccessRepository::new(pool.clone())
        .resolve_corpus(f.owner)
        .await?;
    assert!(
        f.repo
            .recover_connected_command(
                renewed,
                &denied_corpus,
                request.operation_id,
                locator(f.controller)
            )
            .await
            .is_err()
    );
    Ok(())
}

#[sqlx::test(migrator = "ferrex_core::MIGRATOR")]
async fn connected_recovery_missing_evidence_refuses_and_endpoint_identity_is_immutable(
    pool: PgPool,
) -> Result<()> {
    let f = fixture(&pool).await?;
    let c = crypto()?;
    let token = refresh_token(&pool, &c, f.controller).await?;
    let request = command(&f, Action::Pause);
    f.repo
        .submit_connected_command(f.controller, &f.corpus, request.clone())
        .await?;
    let renewed = rotate(&pool, c, &token).await?;
    assert!(
        recover(&f, renewed, request.operation_id, f.controller)
            .await
            .is_ok()
    );
    assert!(
        recover(&f, renewed, Uuid::now_v7(), f.controller)
            .await
            .is_err()
    );
    assert!(sqlx::query("UPDATE companion_connected_operations SET controller_client_device_id=$3 WHERE owner_id=$1 AND id=$2")
        .bind(f.owner).bind(request.operation_id).bind(Uuid::now_v7()).execute(&pool).await.is_err());
    // A genuinely pre054 row retains NULL identity. It cannot be backfilled.
    let legacy_id = Uuid::now_v7();
    sqlx::query("INSERT INTO companion_connected_operations(owner_id,id,controller_session_id,receiver_session_id,incarnation,grant_id,request,digest,document,execution,expires_at,retained_until) SELECT owner_id,$3,controller_session_id,receiver_session_id,incarnation,grant_id,request,digest,document,'cancelled',expires_at,retained_until FROM companion_connected_operations WHERE owner_id=$1 AND id=$2")
        .bind(f.owner).bind(request.operation_id).bind(legacy_id).execute(&pool).await?;
    assert!(recover(&f, renewed, legacy_id, f.controller).await.is_err());
    assert!(sqlx::query("UPDATE companion_connected_operations SET endpoint_identity_version=1,origin_server_id=$3,controller_device_session_id=$3,controller_client_device_id=$3,receiver_device_session_id=$3,receiver_client_device_id=$3 WHERE owner_id=$1 AND id=$2")
        .bind(f.owner).bind(legacy_id).bind(Uuid::now_v7()).execute(&pool).await.is_err());
    sqlx::query("DELETE FROM auth_refresh_tokens WHERE session_id=$1")
        .bind(f.controller.auth_session_id)
        .execute(&pool)
        .await?;
    assert!(
        recover(&f, renewed, request.operation_id, f.controller)
            .await
            .is_err()
    );
    Ok(())
}
