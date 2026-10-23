use axum::{
    extract::{MatchedPath, Request, State},
    http::{StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use ferrex_core::{
    api::types::ApiResponse,
    domain::users::{
        auth::domain::{
            services::AuthenticationError, value_objects::SessionScope,
        },
        rbac::UserPermissions,
        user::User,
    },
};

use crate::infra::app_state::AppState;

/// Identity of the already validated login; never supplied by request payloads.
#[derive(Clone, Copy, Debug)]
pub struct ValidatedAuthSessionContext {
    pub session_id: uuid::Uuid,
}

/// Remote presence authenticates a device login without reading content or RBAC.
pub async fn remote_auth_middleware(
    State(state): State<AppState>,
    mut request: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    let token = extract_bearer_token(&request)?;

    let session = state
        .auth_service()
        .validate_session_token(&token)
        .await
        .map_err(map_authentication_error_to_status)?;

    // PIN bearer access requires server-recorded proof and an explicit viewing
    // route. URL tickets and legacy unmarked playback sessions stay stream-only.
    if session.scope != SessionScope::Full {
        let permitted = session.pin_authenticated
            && request
                .extensions()
                .get::<MatchedPath>()
                .is_some_and(|route| {
                    super::pin_session_policy::permits(
                        request.method(),
                        route.as_str(),
                    )
                });
        if !permitted {
            return Err(StatusCode::FORBIDDEN);
        }
    }

    let user = state
        .unit_of_work()
        .users
        .get_user_by_id(session.user_id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .ok_or(StatusCode::UNAUTHORIZED)?;

    if !user.is_active {
        return Err(StatusCode::UNAUTHORIZED);
    }

    request
        .extensions_mut()
        .insert(ValidatedAuthSessionContext {
            session_id: session.session_id,
        });
    request.extensions_mut().insert(user);
    Ok(next.run(request).await)
}

pub async fn auth_middleware(
    State(state): State<AppState>,
    mut request: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    let token = extract_bearer_token(&request)?;

    let session = state
        .auth_service()
        .validate_session_token(&token)
        .await
        .map_err(map_authentication_error_to_status)?;

    // PIN bearer access requires server-recorded proof and an explicit viewing
    // route. URL tickets and legacy unmarked playback sessions stay stream-only.
    if session.scope != SessionScope::Full {
        let permitted = session.pin_authenticated
            && request
                .extensions()
                .get::<MatchedPath>()
                .is_some_and(|route| {
                    super::pin_session_policy::permits(
                        request.method(),
                        route.as_str(),
                    )
                });
        if !permitted {
            return Err(StatusCode::FORBIDDEN);
        }
    }

    let user = state
        .unit_of_work()
        .users
        .get_user_by_id(session.user_id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
        .ok_or(StatusCode::UNAUTHORIZED)?;

    if !user.is_active {
        return Err(StatusCode::UNAUTHORIZED);
    }

    let corpus = state
        .unit_of_work()
        .content_access
        .resolve_corpus(user.id)
        .await
        .map_err(|err| match err {
            ferrex_core::error::MediaError::NotFound(_) => {
                StatusCode::UNAUTHORIZED
            }
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        })?;

    let permissions = state
        .unit_of_work()
        .rbac
        .get_user_permissions(user.id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    // Scanning is an administrative operation. Global monitoring contains
    // paths/counts for the full server and is unavailable to restricted accounts.
    let path = request.uri().path();
    if path.starts_with("/api/v1/intelligence")
        || path.starts_with("/api/v1/lab")
    {
        let policy = state
            .unit_of_work()
            .content_access
            .get_policy(user.id)
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        if !policy.all_libraries {
            return Err(StatusCode::FORBIDDEN);
        }
    }
    if path == ferrex_core::api::routes::v1::admin::STATS
        || path == ferrex_core::api::routes::v1::admin::MEDIA_ROOT_BROWSER
        || path.starts_with("/api/v1/admin/dev/")
        || path.starts_with("/api/v1/admin/demo/")
    {
        let policy = state
            .unit_of_work()
            .content_access
            .get_policy(user.id)
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        if !policy.all_libraries {
            return Err(StatusCode::FORBIDDEN);
        }
    }
    if path.starts_with("/api/v1/scan/") {
        if !permissions.has_permission("libraries:scan") {
            return Err(StatusCode::FORBIDDEN);
        }
        let policy = state
            .unit_of_work()
            .content_access
            .get_policy(user.id)
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        if !policy.all_libraries {
            return Err(StatusCode::FORBIDDEN);
        }
    }
    if let Some(rest) = path.strip_prefix("/api/v1/libraries/") {
        let id = rest
            .split('/')
            .next()
            .and_then(|id| uuid::Uuid::parse_str(id).ok());
        if let Some(id) = id {
            if !corpus.permits_library(ferrex_core::types::LibraryId(id)) {
                return Err(StatusCode::NOT_FOUND);
            }
            if rest.contains("/scans:")
                && !permissions.has_permission("libraries:scan")
            {
                return Err(StatusCode::FORBIDDEN);
            }
        }
    }

    request
        .extensions_mut()
        .insert(ValidatedAuthSessionContext {
            session_id: session.session_id,
        });
    request.extensions_mut().insert(corpus);
    request.extensions_mut().insert(user);
    request.extensions_mut().insert(permissions);
    request.extensions_mut().insert(session.device_session_id);
    request.extensions_mut().insert(session.scope);

    Ok(next.run(request).await)
}

pub async fn optional_auth_middleware(
    State(state): State<AppState>,
    mut request: Request,
    next: Next,
) -> Response {
    if let Ok(token) = extract_bearer_token(&request)
        && let Ok(session) =
            state.auth_service().validate_session_token(&token).await
        && let Ok(Some(user)) = state
            .unit_of_work()
            .users
            .get_user_by_id(session.user_id)
            .await
    {
        if let Ok(permissions) = state
            .unit_of_work()
            .rbac
            .get_user_permissions(user.id)
            .await
        {
            request.extensions_mut().insert(permissions);
        }
        request.extensions_mut().insert(user);
        request.extensions_mut().insert(session.device_session_id);
        request.extensions_mut().insert(session.scope);
    }

    next.run(request).await
}

pub async fn admin_middleware(request: Request, next: Next) -> Response {
    if request.extensions().get::<User>().is_none() {
        return (
            StatusCode::UNAUTHORIZED,
            axum::Json(ApiResponse::<()>::error(
                "Authentication required".to_string(),
            )),
        )
            .into_response();
    }

    let permissions = match request.extensions().get::<UserPermissions>() {
        Some(perms) => perms,
        None => {
            return (
                StatusCode::FORBIDDEN,
                axum::Json(ApiResponse::<()>::error(
                    "Permission system not initialized".to_string(),
                )),
            )
                .into_response();
        }
    };

    if let Err(response) =
        ensure_admin_scope(request.extensions().get::<SessionScope>())
    {
        return *response;
    }

    if !permissions.has_role("admin")
        && !permissions.has_all_permissions(&[
            "users:read",
            "users:create",
            "users:update",
            "users:delete",
            "users:manage_roles",
        ])
    {
        return (
            StatusCode::FORBIDDEN,
            axum::Json(ApiResponse::<()>::error(
                "Admin access required".to_string(),
            )),
        )
            .into_response();
    }

    next.run(request).await
}

fn extract_bearer_token(request: &Request) -> Result<String, StatusCode> {
    let auth_header = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .ok_or(StatusCode::UNAUTHORIZED)?;

    if !auth_header.starts_with("Bearer ") {
        return Err(StatusCode::UNAUTHORIZED);
    }

    Ok(auth_header[7..].to_string())
}

fn map_authentication_error_to_status(err: AuthenticationError) -> StatusCode {
    match err {
        AuthenticationError::InvalidCredentials
        | AuthenticationError::InvalidPin
        | AuthenticationError::TooManyFailedAttempts
        | AuthenticationError::DeviceNotFound
        | AuthenticationError::DeviceNotTrusted
        | AuthenticationError::SessionExpired
        | AuthenticationError::UserNotFound => StatusCode::UNAUTHORIZED,
        AuthenticationError::DatabaseError(_) => {
            StatusCode::INTERNAL_SERVER_ERROR
        }
    }
}

fn ensure_full_session_scope(
    scope: Option<&SessionScope>,
) -> Result<(), StatusCode> {
    let scope = scope.ok_or(StatusCode::UNAUTHORIZED)?;

    if *scope != SessionScope::Full {
        return Err(StatusCode::FORBIDDEN);
    }

    Ok(())
}

fn ensure_admin_scope(
    scope: Option<&SessionScope>,
) -> Result<(), Box<Response>> {
    ensure_full_session_scope(scope).map_err(|status| {
        let message = if status == StatusCode::UNAUTHORIZED {
            "Authentication scope missing"
        } else {
            "Full authentication required for admin actions"
        };
        Box::new(
            (
                status,
                axum::Json(ApiResponse::<()>::error(message.to_string())),
            )
                .into_response(),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_scope_returns_unauthorized() {
        assert_eq!(
            ensure_full_session_scope(None),
            Err(StatusCode::UNAUTHORIZED)
        );

        let response =
            ensure_admin_scope(None).expect_err("expected unauthorized");
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    }

    #[test]
    fn playback_scope_is_rejected() {
        assert_eq!(
            ensure_full_session_scope(Some(&SessionScope::Playback)),
            Err(StatusCode::FORBIDDEN)
        );

        let response = ensure_admin_scope(Some(&SessionScope::Playback))
            .expect_err("playback scope should be rejected");
        assert_eq!(response.status(), StatusCode::FORBIDDEN);
    }

    #[test]
    fn full_scope_is_allowed() {
        ensure_full_session_scope(Some(&SessionScope::Full))
            .expect("full scope should pass");
        ensure_admin_scope(Some(&SessionScope::Full))
            .expect("full scope should pass");
    }
}
