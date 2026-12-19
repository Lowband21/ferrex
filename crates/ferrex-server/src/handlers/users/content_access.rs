use crate::infra::{app_state::AppState, errors::AppResult};
use axum::{
    Extension, Json,
    extract::{Path, State},
    http::{HeaderMap, HeaderValue, StatusCode, header::CACHE_CONTROL},
};
use chrono::{DateTime, SecondsFormat, Utc};
use ferrex_core::{
    api::types::{
        ApiResponse,
        content_access::{
            AccountContentPolicy, ContentAccessSnapshot,
            UpdateContentAccessRequest,
        },
    },
    domain::{content_access::AuthorizedCorpus, users::user::User},
};
use serde::Serialize;
use uuid::Uuid;

const LEASE_VERSION: &str = "x-ferrex-content-lease";
const LEASE_NONCE: &str = "x-ferrex-verification-nonce";

/// Handler-local additive envelope: legacy Core and Iced DTOs stay unchanged.
#[derive(Serialize)]
pub struct CurrentSnapshotEnvelope {
    #[serde(flatten)]
    response: ApiResponse<ContentAccessSnapshot>,
    #[serde(skip_serializing_if = "Option::is_none")]
    lease: Option<VerificationLeaseV2>,
}

#[derive(Serialize)]
struct VerificationLeaseV2 {
    version: u8,
    request_nonce: String,
    server_now: String,
}

fn no_store() -> HeaderMap {
    let mut headers = HeaderMap::new();
    headers.insert(CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers
}

fn lease_nonce(headers: &HeaderMap) -> Result<Option<String>, StatusCode> {
    let versions: Vec<_> = headers.get_all(LEASE_VERSION).iter().collect();
    let nonces: Vec<_> = headers.get_all(LEASE_NONCE).iter().collect();
    if versions.is_empty() && nonces.is_empty() {
        return Ok(None);
    }
    if versions.len() != 1
        || nonces.len() != 1
        || versions[0].as_bytes() != b"2"
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    let nonce = nonces[0].to_str().map_err(|_| StatusCode::BAD_REQUEST)?;
    if nonce.len() != 32
        || !nonce
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    Ok(Some(nonce.to_owned()))
}

fn snapshot_response(
    snapshot: ContentAccessSnapshot,
    nonce: Option<String>,
    server_now: DateTime<Utc>,
) -> (HeaderMap, Json<CurrentSnapshotEnvelope>) {
    (
        no_store(),
        Json(CurrentSnapshotEnvelope {
            response: ApiResponse::success(snapshot),
            lease: nonce.map(|request_nonce| VerificationLeaseV2 {
                version: 2,
                request_nonce,
                server_now: server_now
                    .to_rfc3339_opts(SecondsFormat::Nanos, true),
            }),
        }),
    )
}

/// This route remains behind the existing authenticated AuthorizedCorpus middleware.
/// The nonce binds a fresh sample to this request; it does not authenticate HTTP transport.
pub async fn current_snapshot(
    Extension(corpus): Extension<AuthorizedCorpus>,
    headers: HeaderMap,
) -> Result<(HeaderMap, Json<CurrentSnapshotEnvelope>), (StatusCode, HeaderMap)>
{
    let nonce = lease_nonce(&headers).map_err(|status| (status, no_store()))?;
    let snapshot = corpus.verification_snapshot(Utc::now());
    // A separate sample after snapshot construction; never derive this from verified_at.
    Ok(snapshot_response(snapshot, nonce, Utc::now()))
}

pub async fn verify_snapshot(
    Extension(corpus): Extension<AuthorizedCorpus>,
    Json(snapshot): Json<ContentAccessSnapshot>,
) -> Json<ApiResponse<bool>> {
    Json(ApiResponse::success(
        corpus.verifies_snapshot(&snapshot, Utc::now()),
    ))
}

/// Route is behind full-session administrator middleware; account identity in
/// the path is the *target*, never the authority used to grant access.
pub async fn get_policy(
    State(state): State<AppState>,
    Extension(admin): Extension<User>,
    Path(account_id): Path<Uuid>,
) -> AppResult<Json<ApiResponse<AccountContentPolicy>>> {
    Ok(Json(ApiResponse::success(
        state
            .unit_of_work()
            .content_access
            .get_policy(account_id, admin.id)
            .await?,
    )))
}
pub async fn update_policy(
    State(state): State<AppState>,
    Extension(admin): Extension<User>,
    Path(account_id): Path<Uuid>,
    Json(request): Json<UpdateContentAccessRequest>,
) -> AppResult<Json<ApiResponse<AccountContentPolicy>>> {
    Ok(Json(ApiResponse::success(
        state
            .unit_of_work()
            .content_access
            .update_policy(account_id, admin.id, request)
            .await?,
    )))
}

#[cfg(test)]
mod lease_tests {
    use super::*;
    use chrono::Duration;

    fn snapshot() -> ContentAccessSnapshot {
        let verified_at =
            DateTime::parse_from_rfc3339("2026-10-12T11:58:35.515189501Z")
                .unwrap()
                .with_timezone(&Utc);
        ContentAccessSnapshot {
            account_id: Uuid::from_u128(1),
            server_id: Uuid::from_u128(2),
            policy_revision: 1,
            corpus_revision: 2,
            permitted_library_ids: vec![],
            verified_at,
            expires_at: verified_at + Duration::hours(24),
        }
    }

    #[test]
    fn legacy_body_is_exact_existing_envelope_and_response_is_not_cacheable() {
        let snapshot = snapshot();
        let expected =
            serde_json::to_vec(&ApiResponse::success(snapshot.clone()))
                .unwrap();
        let (headers, Json(body)) =
            snapshot_response(snapshot.clone(), None, snapshot.verified_at);
        assert_eq!(headers[CACHE_CONTROL], "no-store");
        assert_eq!(serde_json::to_vec(&body).unwrap(), expected);
        assert_eq!(lease_nonce(&HeaderMap::new()).unwrap(), None);
    }

    #[test]
    fn v2_echoes_nonce_and_independent_nanosecond_sample_without_changing_data()
    {
        let snapshot = snapshot();
        let nonce = "0123456789abcdef0123456789abcdef";
        let mut request = HeaderMap::new();
        request.insert(LEASE_VERSION, HeaderValue::from_static("2"));
        request.insert(LEASE_NONCE, HeaderValue::from_static(nonce));
        let sampled = snapshot.verified_at + Duration::nanoseconds(123);
        let (headers, Json(body)) = snapshot_response(
            snapshot.clone(),
            lease_nonce(&request).unwrap(),
            sampled,
        );
        let body = serde_json::to_value(body).unwrap();
        assert_eq!(headers[CACHE_CONTROL], "no-store");
        assert_eq!(body["data"], serde_json::to_value(snapshot).unwrap());
        assert_eq!(body["status"], "success");
        assert_eq!(body["lease"]["version"], 2);
        assert_eq!(body["lease"]["request_nonce"], nonce);
        assert_eq!(
            body["lease"]["server_now"],
            "2026-10-12T11:58:35.515189624Z"
        );
    }

    #[test]
    fn partial_duplicate_unknown_or_malformed_negotiation_is_rejected() {
        let good = "0123456789abcdef0123456789abcdef";
        for (version, nonce) in [
            (Some("2"), None),
            (None, Some(good)),
            (Some("3"), Some(good)),
            (Some(" 2"), Some(good)),
            (Some("2"), Some("ABCDEF0123456789abcdef0123456789")),
            (Some("2"), Some("0123456789abcdef0123456789abcdeg")),
            (Some("2"), Some("short")),
        ] {
            let mut headers = HeaderMap::new();
            if let Some(value) = version {
                headers.insert(
                    LEASE_VERSION,
                    HeaderValue::from_str(value).unwrap(),
                );
            }
            if let Some(value) = nonce {
                headers
                    .insert(LEASE_NONCE, HeaderValue::from_str(value).unwrap());
            }
            assert_eq!(lease_nonce(&headers), Err(StatusCode::BAD_REQUEST));
        }
        for duplicate in [LEASE_VERSION, LEASE_NONCE] {
            let mut headers = HeaderMap::new();
            headers.insert(LEASE_VERSION, HeaderValue::from_static("2"));
            headers.insert(LEASE_NONCE, HeaderValue::from_static(good));
            headers.append(duplicate, headers[duplicate].clone());
            assert_eq!(lease_nonce(&headers), Err(StatusCode::BAD_REQUEST));
        }
        assert_eq!(no_store()[CACHE_CONTROL], "no-store");
    }
}
