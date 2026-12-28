//! Device-aware authentication handlers built on the new auth domain services.

use axum::{
    Extension, Json,
    extract::{ConnectInfo, State},
    http::HeaderMap,
};
use base64::Engine as _;
use chrono::{Duration, Utc};
use ferrex_core::{
    api::types::{ApiResponse, device_enrollment::EnrollmentPurpose},
    domain::users::{
        auth::{
            AuthError,
            device::{
                AuthDeviceStatus, AuthenticatedDevice, DeviceInfo,
                DeviceRegistration, Platform,
            },
            domain::{
                aggregates::{
                    DeviceSession, DeviceSessionClientMetadata, DeviceStatus,
                },
                services::{
                    AuthEventContext, AuthenticationError, DeviceAccessChange,
                    DeviceTrustError, PinManagementError, SignIn, TokenBundle,
                },
                value_objects::{DeviceFingerprint, PinPolicy},
            },
            policy::{
                AuthSecuritySettings, DeviceTrustPolicy, PinSecurityPolicy,
            },
        },
        user::User,
    },
};
use serde::{Deserialize, Serialize};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::net::{IpAddr, SocketAddr};

use tracing::info;
use uuid::Uuid;

use crate::handlers::users::security_settings_handlers::{
    DeviceTrustPolicyResponse, PinPolicyResponse,
};
use crate::{
    application::auth::AuthFacadeError,
    infra::{
        app_state::AppState,
        errors::{AppError, AppResult},
    },
};
use ferrex_core::domain::users::auth::domain::services::AuthenticationError as CoreAuthError;

#[derive(Deserialize)]
pub struct DeviceLoginRequest {
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub password: String,
    pub two_factor_code: Option<String>,
    pub oidc_code: Option<String>,
    pub expected_user_id: Option<Uuid>,
    pub device_info: Option<DeviceInfo>,
    /// Whether to remember this device. When omitted, the persisted server
    /// device trust policy supplies the default.
    #[serde(default)]
    pub remember_device: Option<bool>,
    /// Optional device public key for possession validation (base64-encoded)
    #[serde(default)]
    pub device_public_key: Option<String>,
    /// Optional algorithm for device public key (default: ed25519)
    #[serde(default)]
    pub device_key_alg: Option<String>,
}

impl std::fmt::Debug for DeviceLoginRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DeviceLoginRequest(..)")
    }
}

#[derive(Debug, Deserialize)]
pub struct PinLoginRequest {
    pub device_id: Uuid,
    /// Client-derived PIN proof (raw PIN must never be sent)
    pub client_proof: String,
    /// Challenge id obtained from PIN challenge endpoint
    pub challenge_id: Uuid,
    /// Base64-encoded device signature over ("Ferrex-PIN-v1" || challenge_id || nonce || user_uuid)
    pub device_signature: String,
}

#[derive(Debug, Serialize)]
pub struct DeviceAuthToken {
    pub access_token: String,
    /// Backwards-compatible alias for older device clients.
    pub session_token: String,
    pub refresh_token: String,
    pub expires_in: u32,
    pub session_id: Option<Uuid>,
    pub device_session_id: Option<Uuid>,
    pub user_id: Option<Uuid>,
    pub scope:
        ferrex_core::domain::users::auth::domain::value_objects::SessionScope,
    pub device_registration: Option<DeviceRegistration>,
    pub requires_pin_setup: bool,
    /// A hint for remembered logins. Enrollment rechecks the account under lock.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pin_enrollment: Option<EnrollmentPurpose>,
    pub pin_policy: PinPolicyResponse,
    pub device_trust_policy: DeviceTrustPolicyResponse,
}

#[derive(Debug, Serialize)]
pub struct KnownDeviceProfilesResponse {
    pub known_device: bool,
    pub users: Vec<KnownDeviceUserCard>,
}

#[derive(Debug, Serialize)]
pub struct KnownDeviceUserCard {
    pub id: Uuid,
    pub username: String,
    pub display_name: String,
    pub avatar_url: Option<String>,
    pub has_pin: bool,
}

#[derive(Debug, Deserialize)]
pub struct KnownDeviceProfilesRequest {
    pub device_info: Option<DeviceInfo>,
}

#[derive(Debug, Serialize)]
pub struct DeviceAuthStatus {
    pub device_registered: bool,
    pub has_pin: bool,
    pub remaining_attempts: Option<u8>,
    pub pin_policy: PinPolicyResponse,
    pub device_trust_policy: DeviceTrustPolicyResponse,
}

#[derive(Debug, Deserialize)]
pub struct SetPinRequest {
    pub device_id: Uuid,
    /// Client-derived PIN proof (raw PIN must never be sent)
    pub client_proof: String,
    /// Challenge id obtained from PIN challenge endpoint
    pub challenge_id: Uuid,
    /// Base64-encoded device signature over challenge
    pub device_signature: String,
}

#[derive(Debug, Deserialize)]
pub struct DeviceTarget {
    /// Server registration UUID from the account device list.
    pub device_id: Uuid,
}

#[derive(Debug, Deserialize)]
pub struct ChangePinRequest {
    pub device_id: Uuid,
    /// Current PIN client proof
    pub current_proof: String,
    /// New PIN client proof
    pub new_proof: String,
    /// Challenge id obtained from PIN challenge endpoint
    pub challenge_id: Uuid,
    /// Base64-encoded device signature over challenge
    pub device_signature: String,
}

#[derive(Debug, Deserialize)]
pub struct RemovePinRequest {
    pub device_id: Uuid,
    /// Current PIN client proof
    pub current_proof: String,
    /// Challenge id obtained from PIN challenge endpoint
    pub challenge_id: Uuid,
    /// Base64-encoded device signature over challenge
    pub device_signature: String,
}

pub(super) async fn load_security_settings(
    state: &AppState,
) -> AppResult<AuthSecuritySettings> {
    state
        .unit_of_work()
        .security_settings
        .get_settings()
        .await
        .map_err(|e| {
            AppError::internal_logged("Failed to load security settings", e)
        })
}

fn trust_duration(policy: &DeviceTrustPolicy) -> Duration {
    Duration::days(i64::from(policy.trust_duration_days))
}

fn pin_lockout_duration(policy: &DeviceTrustPolicy) -> Duration {
    Duration::minutes(i64::from(policy.pin_lockout_minutes))
}

fn server_pin_policy(policy: &PinSecurityPolicy) -> PinPolicy {
    PinPolicy {
        min_length: usize::from(policy.min_length),
        max_length: usize::from(policy.max_length),
        check_patterns: policy.reject_repeated_digits,
        max_consecutive: usize::from(policy.max_consecutive_identical),
        check_sequential: policy.reject_sequential_digits,
    }
}

pub async fn device_login(
    State(state): State<AppState>,
    headers: HeaderMap,
    connect: Option<Extension<ConnectInfo<SocketAddr>>>,
    Json(request): Json<DeviceLoginRequest>,
) -> AppResult<Json<ApiResponse<DeviceAuthToken>>> {
    let device_info = extract_device_info(&headers, request.device_info);
    let fingerprint = generate_device_fingerprint(&device_info, &headers)
        .map_err(AppError::bad_request)?;

    let public_key = validate_device_public_key(
        request.device_public_key.as_deref(),
        request.device_key_alg.as_deref(),
    )?;

    let security_settings = load_security_settings(&state).await?;
    let trust_policy = &security_settings.device_trust_policy;
    let remember_device = request
        .remember_device
        .unwrap_or(trust_policy.remember_device_default);

    if remember_device && public_key.is_none() {
        return Err(AppError::bad_request(
            "remember_device requires a registered device_public_key"
                .to_string(),
        ));
    }

    let device_trust_duration = trust_duration(trust_policy);

    let mut context = build_event_context(
        &headers,
        connect.map(|Extension(ConnectInfo(addr))| addr.ip()),
    );
    context
        .insert_metadata("device_name", json!(device_info.device_name.clone()));
    context.insert_metadata("remember_device", json!(remember_device));

    let (device_key_alg, device_public_key) = public_key
        .map(|(alg, key)| (Some(alg), Some(key)))
        .unwrap_or((None, None));

    let metadata = DeviceSessionClientMetadata {
        platform: Some(device_info.platform.as_ref().to_string()),
        app_version: Some(device_info.app_version.clone()),
        hardware_id: device_info.hardware_id.clone(),
        device_public_key,
        device_key_alg,
        trusted_until: remember_device
            .then(|| Utc::now() + device_trust_duration),
        auto_login_enabled: Some(remember_device),
        metadata: Some(json!({
            "device_id": device_info.device_id,
            "remember_device": remember_device,
        })),
    };

    let facade = state.auth_facade().clone();

    let proof = match request.oidc_code {
        Some(code)
            if request.username.is_empty()
                && request.password.is_empty()
                && request.two_factor_code.is_none() =>
        {
            let grant = state.oidc.redeem(&code)?;
            if request
                .expected_user_id
                .is_some_and(|id| !grant.matches_account(id))
            {
                return Err(AppError::unauthorized(
                    "The provider account did not match",
                ));
            }
            SignIn::OpenId(grant)
        }
        Some(_) => {
            return Err(AppError::bad_request("Choose one sign-in method"));
        }
        None if request.expected_user_id.is_some() => {
            return Err(AppError::bad_request(
                "Expected account requires a provider code",
            ));
        }
        None => SignIn::Password {
            username: &request.username,
            password: &request.password,
            code: request.two_factor_code.as_deref(),
        },
    };
    let (bundle, session) = facade
        .device_sign_in(
            proof,
            fingerprint,
            device_info.device_name.clone(),
            metadata,
            device_trust_duration,
            context,
        )
        .await
        .map_err(map_facade_error)?;

    // remember_device is intentionally per-device. The legacy user preference
    // remains a client default and is not mutated by this device contract.
    info!(
        user_id = %bundle.user_id,
        device_session = %session.id(),
        "device login successful"
    );

    let mut result = bundle_to_device_auth_token(
        bundle,
        Some(device_session_to_device_registration(&session)),
        !session.has_pin(),
        &security_settings,
    );

    // The legacy flags describe the account. A new device may still need
    // to prove possession of that PIN before it can use playback sign-in.
    if remember_device && (!session.is_trusted() || !session.has_pin()) {
        result.pin_enrollment = Some(if session.has_pin() {
            EnrollmentPurpose::VerifyExisting
        } else {
            EnrollmentPurpose::CreateIfAbsent
        });
    }

    Ok(Json(ApiResponse::success(result)))
}

pub async fn pin_login(
    State(state): State<AppState>,
    Json(request): Json<PinLoginRequest>,
) -> AppResult<Json<ApiResponse<DeviceAuthToken>>> {
    // Global rate limiting middleware enforces PIN auth limits.
    // Decode device signature
    let sig = base64::engine::general_purpose::STANDARD
        .decode(request.device_signature.as_bytes())
        .map_err(|_| {
            AppError::bad_request(
                "invalid device_signature encoding".to_string(),
            )
        })?;
    let security_settings = load_security_settings(&state).await?;
    let trust_policy = &security_settings.device_trust_policy;
    let bundle = state
        .auth_service()
        .authenticate_with_pin_session_with_policy(
            request.device_id,
            &request.client_proof,
            request.challenge_id,
            &sig,
            trust_policy.pin_max_attempts,
            pin_lockout_duration(trust_policy),
            trust_duration(trust_policy),
        )
        .await
        .map_err(map_authentication_error)?;

    let session = state
        .auth_facade()
        .get_device_by_id(request.device_id)
        .await
        .map_err(map_facade_error)?;

    let result = bundle_to_device_auth_token(
        bundle,
        Some(device_session_to_device_registration(&session)),
        false,
        &security_settings,
    );

    Ok(Json(ApiResponse::success(result)))
}

#[derive(Debug, Deserialize)]
pub struct PinChallengeRequest {
    pub device_id: Uuid,
}

#[derive(Debug, Serialize)]
pub struct PinChallengeResponse {
    pub challenge_id: Uuid,
    pub nonce: String, // base64
    pub expires_in_secs: i64,
    pub pin_salt: String, // base64
}

/// Issue a device possession challenge for PIN login
pub async fn pin_challenge(
    State(state): State<AppState>,
    Json(request): Json<PinChallengeRequest>,
) -> AppResult<Json<ApiResponse<PinChallengeResponse>>> {
    let facade = state.auth_facade().clone();
    // Global rate limiting middleware enforces challenge issuance limits.
    let session = facade
        .get_device_by_id(request.device_id)
        .await
        .map_err(map_facade_error)?;
    let user_id = session.user_id();
    let pin_salt = facade
        .get_pin_client_salt(user_id)
        .await
        .map_err(map_facade_error)?;
    // 2 minute TTL
    let (id, nonce) = state
        .auth_service()
        .create_device_challenge(request.device_id, 120)
        .await
        .map_err(map_authentication_error)?;
    let nonce_b64 = base64::engine::general_purpose::STANDARD.encode(nonce);
    let pin_salt_b64 =
        base64::engine::general_purpose::STANDARD.encode(pin_salt);
    Ok(Json(ApiResponse::success(PinChallengeResponse {
        challenge_id: id,
        nonce: nonce_b64,
        expires_in_secs: 120,
        pin_salt: pin_salt_b64,
    })))
}

pub async fn known_device_profiles(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<KnownDeviceProfilesRequest>,
) -> AppResult<Json<ApiResponse<KnownDeviceProfilesResponse>>> {
    let device_info = extract_device_info(&headers, request.device_info);
    let fingerprint = generate_device_fingerprint(&device_info, &headers)
        .map_err(AppError::bad_request)?;

    let (known_device, users, pin_map) = state
        .auth_facade()
        .device_user_listing(&fingerprint)
        .await
        .map_err(map_facade_error)?;

    let cards = users
        .into_iter()
        .map(|user| KnownDeviceUserCard {
            id: user.id,
            username: user.username,
            display_name: user.display_name,
            avatar_url: user.avatar_url,
            has_pin: pin_map.get(&user.id).copied().unwrap_or(false),
        })
        .collect();

    Ok(Json(ApiResponse::success(KnownDeviceProfilesResponse {
        known_device,
        users: cards,
    })))
}

pub async fn set_device_pin(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Json(request): Json<SetPinRequest>,
) -> AppResult<Json<ApiResponse<()>>> {
    let facade = state.auth_facade().clone();
    let session = facade
        .get_device_by_id(request.device_id)
        .await
        .map_err(map_facade_error)?;

    if session.user_id() != user.id {
        return Err(AppError::forbidden(
            "Device not owned by user".to_string(),
        ));
    }

    // Device must have a registered public key
    if session.device_public_key().is_none() {
        return Err(AppError::bad_request(
            "device key not registered; cannot set PIN".to_string(),
        ));
    }

    // Verify device possession via atomic challenge consumption
    let sig = base64::engine::general_purpose::STANDARD
        .decode(request.device_signature.as_bytes())
        .map_err(|_| {
            AppError::bad_request(
                "invalid device_signature encoding".to_string(),
            )
        })?;
    state
        .auth_service()
        .verify_device_possession(request.device_id, request.challenge_id, &sig)
        .await
        .map_err(map_core_auth_error)?;

    let security_settings = load_security_settings(&state).await?;
    let policy = server_pin_policy(&security_settings.pin_policy);
    facade
        .set_device_pin(
            user.id,
            request.device_id,
            request.client_proof,
            &policy,
            trust_duration(&security_settings.device_trust_policy),
            None,
        )
        .await
        .map_err(map_facade_error)?;

    Ok(Json(ApiResponse::success(())))
}

pub async fn check_device_status(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    axum::extract::Query(query): axum::extract::Query<DeviceStatusQuery>,
) -> AppResult<Json<ApiResponse<DeviceAuthStatus>>> {
    let security_settings = load_security_settings(&state).await?;
    let max_attempts = security_settings.device_trust_policy.pin_max_attempts;
    let pin_policy = PinPolicyResponse::from(&security_settings.pin_policy);
    let device_trust_policy =
        DeviceTrustPolicyResponse::from(&security_settings.device_trust_policy);
    let build_status =
        |device_registered, has_pin, remaining_attempts| DeviceAuthStatus {
            device_registered,
            has_pin,
            remaining_attempts,
            pin_policy: pin_policy.clone(),
            device_trust_policy: device_trust_policy.clone(),
        };

    let facade = state.auth_facade().clone();
    let status = match facade.get_device_by_id(query.device_id).await {
        Ok(session) if session.user_id() == user.id => {
            if matches!(session.status(), DeviceStatus::Revoked) {
                build_status(false, false, Some(0))
            } else {
                let remaining =
                    max_attempts.saturating_sub(session.failed_attempts());
                build_status(
                    true,
                    session.is_trusted() && session.has_pin(),
                    Some(remaining),
                )
            }
        }
        Ok(_) => build_status(false, false, Some(max_attempts)),
        Err(AuthFacadeError::DeviceTrust(_))
        | Err(AuthFacadeError::UserNotFound) => {
            build_status(false, false, Some(max_attempts))
        }
        Err(err) => return Err(map_facade_error(err)),
    };

    Ok(Json(ApiResponse::success(status)))
}

pub async fn list_user_devices(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
) -> AppResult<Json<ApiResponse<Vec<AuthenticatedDevice>>>> {
    let facade = state.auth_facade().clone();
    let sessions = facade
        .list_user_devices(user.id)
        .await
        .map_err(map_facade_error)?;

    let devices = sessions
        .iter()
        .map(device_session_to_authenticated_device)
        .collect();

    Ok(Json(ApiResponse::success(devices)))
}

pub async fn revoke_device(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(actor): Extension<super::middleware::ValidatedAuthSessionContext>,
    Json(request): Json<DeviceTarget>,
) -> AppResult<Json<ApiResponse<()>>> {
    state
        .auth_service()
        .change_device_access(
            user.id,
            actor.session_id,
            request.device_id,
            DeviceAccessChange::Revoke,
        )
        .await
        .map_err(map_core_auth_error)?;
    Ok(Json(ApiResponse::success(())))
}

pub async fn remove_device(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Extension(actor): Extension<super::middleware::ValidatedAuthSessionContext>,
    Json(request): Json<DeviceTarget>,
) -> AppResult<Json<ApiResponse<()>>> {
    state
        .auth_service()
        .change_device_access(
            user.id,
            actor.session_id,
            request.device_id,
            DeviceAccessChange::Remove,
        )
        .await
        .map_err(map_core_auth_error)?;
    Ok(Json(ApiResponse::success(())))
}

pub async fn remove_device_pin(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Json(request): Json<RemovePinRequest>,
) -> AppResult<Json<ApiResponse<()>>> {
    let facade = state.auth_facade().clone();
    let session = facade
        .get_device_by_id(request.device_id)
        .await
        .map_err(map_facade_error)?;

    if session.user_id() != user.id {
        return Err(AppError::forbidden(
            "Device not owned by user".to_string(),
        ));
    }

    if session.device_public_key().is_none() {
        return Err(AppError::bad_request(
            "device key not registered; cannot remove PIN".to_string(),
        ));
    }

    let sig = base64::engine::general_purpose::STANDARD
        .decode(request.device_signature.as_bytes())
        .map_err(|_| {
            AppError::bad_request(
                "invalid device_signature encoding".to_string(),
            )
        })?;
    state
        .auth_service()
        .verify_device_possession(request.device_id, request.challenge_id, &sig)
        .await
        .map_err(map_core_auth_error)?;

    let security_settings = load_security_settings(&state).await?;
    facade
        .clear_device_pin(
            user.id,
            request.device_id,
            &request.current_proof,
            security_settings.device_trust_policy.pin_max_attempts,
            None,
        )
        .await
        .map_err(map_facade_error)?;

    Ok(Json(ApiResponse::success(())))
}

pub async fn change_device_pin(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Json(request): Json<ChangePinRequest>,
) -> AppResult<Json<ApiResponse<()>>> {
    let facade = state.auth_facade().clone();
    let session = facade
        .get_device_by_id(request.device_id)
        .await
        .map_err(map_facade_error)?;

    if session.user_id() != user.id {
        return Err(AppError::forbidden(
            "Device not owned by user".to_string(),
        ));
    }

    // Device must have a registered public key
    if session.device_public_key().is_none() {
        return Err(AppError::bad_request(
            "device key not registered; cannot change PIN".to_string(),
        ));
    }

    // Verify device possession via atomic challenge consumption
    let sig = base64::engine::general_purpose::STANDARD
        .decode(request.device_signature.as_bytes())
        .map_err(|_| {
            AppError::bad_request(
                "invalid device_signature encoding".to_string(),
            )
        })?;
    state
        .auth_service()
        .verify_device_possession(request.device_id, request.challenge_id, &sig)
        .await
        .map_err(map_core_auth_error)?;

    let security_settings = load_security_settings(&state).await?;
    let policy = server_pin_policy(&security_settings.pin_policy);
    let trust_policy = &security_settings.device_trust_policy;
    facade
        .rotate_device_pin(
            user.id,
            request.device_id,
            &request.current_proof,
            request.new_proof,
            &policy,
            trust_policy.pin_max_attempts,
            pin_lockout_duration(trust_policy),
            trust_duration(trust_policy),
            None,
        )
        .await
        .map_err(map_facade_error)?;

    Ok(Json(ApiResponse::success(())))
}

#[derive(Debug, Deserialize)]
pub struct DeviceStatusQuery {
    pub device_id: Uuid,
}

fn extract_device_info(
    headers: &HeaderMap,
    body_device_info: Option<DeviceInfo>,
) -> DeviceInfo {
    let user_agent = headers
        .get("user-agent")
        .and_then(|h| h.to_str().ok())
        .unwrap_or("Unknown");

    body_device_info.unwrap_or_else(|| DeviceInfo {
        device_id: Uuid::now_v7(),
        device_name: format!(
            "{} Device",
            Platform::from_user_agent(user_agent).as_ref()
        ),
        platform: Platform::from_user_agent(user_agent),
        app_version: "1.0.0".to_string(),
        hardware_id: None,
    })
}

fn map_core_auth_error(err: CoreAuthError) -> AppError {
    match err {
        CoreAuthError::SecondFactorRequired
        | CoreAuthError::InvalidCredentials
        | CoreAuthError::InvalidPin => {
            AppError::unauthorized("Invalid authentication".to_string())
        }
        CoreAuthError::TooManyFailedAttempts => {
            AppError::rate_limited("Too many failed attempts".to_string())
        }
        CoreAuthError::DeviceNotFound => {
            AppError::not_found("Device session not found".to_string())
        }
        CoreAuthError::DeviceNotTrusted => {
            AppError::forbidden("Device is not trusted".to_string())
        }
        CoreAuthError::SessionExpired => {
            AppError::unauthorized("Session expired".to_string())
        }
        CoreAuthError::UserNotFound => {
            AppError::not_found("User not found".to_string())
        }
        CoreAuthError::DatabaseError(e) => {
            AppError::internal_logged("Authentication failed", e)
        }
    }
}

pub(super) fn generate_device_fingerprint(
    device_info: &DeviceInfo,
    headers: &HeaderMap,
) -> Result<DeviceFingerprint, String> {
    if device_info.device_id.is_nil() {
        return Err("A device ID is required".into());
    }
    let user_agent = headers
        .get("user-agent")
        .and_then(|h| h.to_str().ok())
        .unwrap_or("Unknown");

    let mut hasher = Sha256::new();
    hasher.update(user_agent.as_bytes());
    hasher.update(device_info.platform.as_ref().as_bytes());
    if let Some(hw_id) = &device_info.hardware_id {
        hasher.update(hw_id.as_bytes());
    }
    hasher.update(device_info.device_id.as_bytes());

    let hash = format!("{:x}", hasher.finalize());
    DeviceFingerprint::from_hash(hash)
        .map_err(|_| "Invalid device fingerprint".to_string())
}

fn validate_device_public_key(
    public_key: Option<&str>,
    key_alg: Option<&str>,
) -> AppResult<Option<(String, String)>> {
    let Some(pk_b64) = public_key else {
        return Ok(None);
    };

    let alg = key_alg.unwrap_or("ed25519");
    if alg != "ed25519" {
        return Err(AppError::bad_request(
            "unsupported device_key_alg".to_string(),
        ));
    }

    let pk_bytes = base64::engine::general_purpose::STANDARD
        .decode(pk_b64.as_bytes())
        .map_err(|_| {
            AppError::bad_request(
                "invalid device_public_key encoding".to_string(),
            )
        })?;
    if pk_bytes.len() != 32 {
        return Err(AppError::bad_request(
            "invalid device_public_key length for ed25519".to_string(),
        ));
    }

    Ok(Some((alg.to_string(), pk_b64.to_string())))
}

/// The audit IP is the socket peer. Forwarded address headers are client
/// supplied and are never trusted here, matching TV authorization and the
/// rate limiter.
fn build_event_context(
    headers: &HeaderMap,
    peer: Option<IpAddr>,
) -> AuthEventContext {
    let user_agent = headers
        .get("user-agent")
        .and_then(|h| h.to_str().ok())
        .map(|s| s.to_string());

    let ip_address = peer
        .map(|ip| match ip {
            IpAddr::V6(v) => v.to_ipv4_mapped().map(IpAddr::V4).unwrap_or(ip),
            _ => ip,
        })
        .map(|ip| ip.to_string());

    AuthEventContext {
        ip_address,
        user_agent,
        ..Default::default()
    }
}

pub(super) fn bundle_to_device_auth_token(
    bundle: TokenBundle,
    registration: Option<DeviceRegistration>,
    requires_pin_setup: bool,
    security_settings: &AuthSecuritySettings,
) -> DeviceAuthToken {
    let expires_in = bundle
        .session_token
        .expires_at()
        .signed_duration_since(Utc::now())
        .num_seconds()
        .max(0) as u32;
    let access_token = bundle.session_token.as_str().to_string();

    DeviceAuthToken {
        access_token: access_token.clone(),
        session_token: access_token,
        refresh_token: bundle.refresh_token.as_str().to_string(),
        expires_in,
        session_id: Some(bundle.session_record_id),
        device_session_id: bundle.device_session_id,
        user_id: Some(bundle.user_id),
        scope: bundle.scope,
        device_registration: registration,
        requires_pin_setup,
        pin_enrollment: None,
        pin_policy: PinPolicyResponse::from(&security_settings.pin_policy),
        device_trust_policy: DeviceTrustPolicyResponse::from(
            &security_settings.device_trust_policy,
        ),
    }
}

pub(super) fn device_session_to_device_registration(
    session: &DeviceSession,
) -> DeviceRegistration {
    DeviceRegistration {
        id: session.id(),
        user_id: session.user_id(),
        device_id: session_device_id(session),
        device_name: session.device_name().to_string(),
        platform: session_platform(session),
        app_version: session.app_version().unwrap_or("unknown").to_string(),
        pin_configured: session.has_pin(),
        registered_at: session.created_at(),
        last_used_at: session.last_activity(),
        expires_at: session.trusted_until(),
        revoked: matches!(session.status(), DeviceStatus::Revoked),
        revoked_by: session.revoked_by(),
        revoked_at: session.revoked_at(),
    }
}

fn session_device_id(session: &DeviceSession) -> Uuid {
    session
        .metadata()
        .get("device_id")
        .and_then(|value| value.as_str())
        .and_then(|value| Uuid::parse_str(value).ok())
        .unwrap_or_else(|| session.id())
}

fn session_platform(session: &DeviceSession) -> Platform {
    match session.platform().unwrap_or("unknown") {
        "macos" => Platform::MacOS,
        "linux" => Platform::Linux,
        "windows" => Platform::Windows,
        "ios" => Platform::IOS,
        "android" => Platform::Android,
        "tvos" => Platform::TvOS,
        "web" => Platform::Web,
        _ => Platform::Unknown,
    }
}

fn device_session_to_authenticated_device(
    session: &DeviceSession,
) -> AuthenticatedDevice {
    AuthenticatedDevice {
        id: session.id(),
        user_id: session.user_id(),
        fingerprint: session.device_fingerprint().as_str().to_string(),
        name: session.device_name().to_string(),
        platform: session_platform(session),
        app_version: session.app_version().map(str::to_string),
        hardware_id: session.hardware_id().map(str::to_string),
        status: map_device_status(session.status()),
        pin_configured: session.has_pin(),
        failed_attempts: i32::from(session.failed_attempts()),
        locked_until: session.locked_until(),
        first_authenticated_by: session.first_authenticated_by(),
        first_authenticated_at: session.first_authenticated_at(),
        trusted_until: session.trusted_until(),
        last_seen_at: session.last_seen_at(),
        last_activity: session.last_activity(),
        auto_login_enabled: session.auto_login_enabled(),
        revoked_by: session.revoked_by(),
        revoked_at: session.revoked_at(),
        revoked_reason: session.revoked_reason().map(str::to_string),
        created_at: session.created_at(),
        updated_at: session.updated_at(),
        metadata: session.metadata().clone(),
    }
}

fn map_device_status(status: DeviceStatus) -> AuthDeviceStatus {
    match status {
        DeviceStatus::Pending => AuthDeviceStatus::Pending,
        DeviceStatus::Trusted => AuthDeviceStatus::Trusted,
        DeviceStatus::Revoked => AuthDeviceStatus::Revoked,
    }
}

fn map_authentication_error(err: AuthenticationError) -> AppError {
    match err {
        AuthenticationError::SecondFactorRequired => AppError::new(
            axum::http::StatusCode::PRECONDITION_REQUIRED,
            "Enter an authenticator or recovery code",
        ),
        AuthenticationError::InvalidCredentials
        | AuthenticationError::InvalidPin => {
            AppError::unauthorized(AuthError::InvalidCredentials.to_string())
        }
        AuthenticationError::TooManyFailedAttempts => AppError::rate_limited(
            "Too many failed authentication attempts".to_string(),
        ),
        AuthenticationError::SessionExpired => {
            AppError::unauthorized(AuthError::SessionExpired.to_string())
        }
        AuthenticationError::DeviceNotFound
        | AuthenticationError::DeviceNotTrusted => AppError::forbidden(
            "Device not eligible for authentication".to_string(),
        ),
        AuthenticationError::UserNotFound => {
            AppError::not_found("User not found".to_string())
        }
        AuthenticationError::DatabaseError(e) => {
            AppError::internal_logged("Authentication failed", e)
        }
    }
}

fn map_device_trust_error(err: DeviceTrustError) -> AppError {
    use DeviceTrustError as E;
    match err {
        E::UserNotFound => AppError::not_found("User not found".to_string()),
        E::UserInactive | E::UserLocked => AppError::forbidden(
            "User is not allowed to authenticate".to_string(),
        ),
        E::DeviceNotFound => {
            AppError::not_found("Device not found".to_string())
        }
        E::DeviceAlreadyTrusted => {
            AppError::conflict("Device already trusted".to_string())
        }
        E::DeviceRevoked => {
            AppError::forbidden("Device has been revoked".to_string())
        }
        E::DeviceNotTrusted => {
            AppError::forbidden("Device is not trusted".to_string())
        }
        E::DatabaseError(e) => {
            AppError::internal_logged("Device trust error", e)
        }
    }
}

fn map_pin_error(err: PinManagementError) -> AppError {
    use PinManagementError as E;
    match err {
        E::UserNotFound => AppError::not_found("User not found".to_string()),
        E::UserInactive | E::UserLocked => {
            AppError::forbidden("User is not allowed to update PIN".to_string())
        }
        E::DeviceNotFound => {
            AppError::not_found("Device not found".to_string())
        }
        E::DeviceRevoked => {
            AppError::forbidden("Device has been revoked".to_string())
        }
        E::PinNotSet => {
            AppError::not_found("PIN is not configured".to_string())
        }
        E::InvalidPinFormat => {
            AppError::bad_request("Invalid PIN format".to_string())
        }
        E::PinVerificationFailed => {
            AppError::unauthorized("PIN verification failed".to_string())
        }
        E::TooManyFailedAttempts => {
            AppError::rate_limited("Too many failed PIN attempts".to_string())
        }
        E::DatabaseError(e) => {
            AppError::internal_logged("PIN management error", e)
        }
    }
}

fn map_facade_error(err: AuthFacadeError) -> AppError {
    match err {
        AuthFacadeError::Authentication(err) => map_authentication_error(err),
        AuthFacadeError::DeviceTrust(err) => map_device_trust_error(err),
        AuthFacadeError::PinManagement(err) => map_pin_error(err),
        AuthFacadeError::UserNotFound => {
            AppError::not_found("User not found".to_string())
        }
        AuthFacadeError::Storage(err) => {
            AppError::internal_logged("Storage error", err)
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct RenameDeviceRequest {
    pub device_id: Uuid,
    pub device_name: String,
}
#[derive(Debug, Serialize)]
pub struct RenameDeviceResponse {
    pub device_id: Uuid,
    pub device_name: String,
}

pub async fn rename_device(
    State(state): State<AppState>,
    Extension(user): Extension<User>,
    Json(request): Json<RenameDeviceRequest>,
) -> AppResult<Json<ApiResponse<RenameDeviceResponse>>> {
    let proposed = request.device_name.trim();
    if proposed.is_empty()
        || proposed.chars().count() > 128
        || proposed.chars().any(char::is_control)
    {
        return Err(AppError::bad_request(
            "Device name must contain 1–128 characters.".to_owned(),
        ));
    }
    let renamed = ferrex_core::domain::users::auth::infrastructure::repositories::device_session_repository::rename_device(
        state.postgres().pool(), user.id, request.device_id, proposed,
    ).await.map_err(|error| AppError::internal(format!("Could not save device name: {error}")))?;
    let Some((client, name)) = renamed else {
        return Err(AppError::forbidden("Device not owned by user".to_owned()));
    };
    if let Some(client_device_id) = client {
        state
            .context()
            .remote()
            .rename(
                ferrex_remote_core::wire::DeviceKey {
                    account_id: user.id,
                    client_device_id,
                },
                ferrex_remote_core::wire::Text::new(name.clone())
                    .expect("bounded device name"),
            )
            .await;
    }
    Ok(Json(ApiResponse::success(RenameDeviceResponse {
        device_id: request.device_id,
        device_name: name,
    })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::StatusCode;

    fn driver_error() -> anyhow::Error {
        anyhow::anyhow!("pool timed out while waiting for an open connection")
    }

    #[test]
    fn database_errors_do_not_expose_driver_text() {
        for (err, public) in [
            (AuthFacadeError::Storage(driver_error()), "Storage error"),
            (
                AuthFacadeError::Authentication(
                    AuthenticationError::DatabaseError(driver_error()),
                ),
                "Authentication failed",
            ),
            (
                AuthFacadeError::DeviceTrust(DeviceTrustError::DatabaseError(
                    driver_error(),
                )),
                "Device trust error",
            ),
            (
                AuthFacadeError::PinManagement(
                    PinManagementError::DatabaseError(driver_error()),
                ),
                "PIN management error",
            ),
        ] {
            let mapped = map_facade_error(err);
            assert_eq!(mapped.status, StatusCode::INTERNAL_SERVER_ERROR);
            assert_eq!(mapped.message, public);
        }
    }

    #[test]
    fn build_event_context_records_the_peer_not_forwarded_headers() {
        let mut forged = HeaderMap::new();
        forged.insert("x-forwarded-for", "10.0.0.5".parse().unwrap());
        forged.insert("x-real-ip", "10.0.0.6".parse().unwrap());
        let peer = "198.51.100.7".parse().ok();
        assert_eq!(
            build_event_context(&forged, peer).ip_address.as_deref(),
            Some("198.51.100.7")
        );
        assert_eq!(build_event_context(&forged, None).ip_address, None);

        let mapped = "::ffff:192.0.2.1".parse().ok();
        assert_eq!(
            build_event_context(&HeaderMap::new(), mapped)
                .ip_address
                .as_deref(),
            Some("192.0.2.1")
        );
    }
}
