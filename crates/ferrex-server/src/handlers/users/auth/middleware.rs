use axum::{
    extract::{ConnectInfo, MatchedPath, Request, State},
    http::{StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use ferrex_core::{
    api::types::ApiResponse,
    domain::content_access::AuthorizedCorpus,
    domain::server_changes::Author,
    domain::users::{
        auth::domain::{
            services::{AuthenticationError, ValidatedSession},
            value_objects::SessionScope,
        },
        rbac::{UserPermissions, permissions::LIBRARIES_SCAN},
        user::User,
    },
};

use crate::infra::{app_state::AppState, author::author_at};
use std::net::SocketAddr;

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
    let token = session_token(&request)?;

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

/// Identity every content-reading route needs: a validated session that may
/// use this route, its active user and that user's freshly resolved corpus.
pub(super) struct ContentAuthentication {
    /// Missing for a program that comes with a key.
    pub session: Option<ValidatedSession>,
    pub user: User,
    pub corpus: AuthorizedCorpus,
}

impl ContentAuthentication {
    fn insert_into(self, request: &mut Request) {
        let extensions = request.extensions_mut();
        extensions.insert(self.corpus);
        extensions.insert(self.user);
        let Some(session) = self.session else {
            extensions.insert(None::<uuid::Uuid>);
            extensions.insert(SessionScope::Full);
            return;
        };
        extensions.insert(ValidatedAuthSessionContext {
            session_id: session.session_id,
        });
        extensions.insert(session.device_session_id);
        extensions.insert(session.scope);
    }
}

/// Shared by [`auth_middleware`] and [`content_auth_middleware`] so the two
/// cannot drift on bearer, PIN scope, account or content-access semantics.
/// Nothing here is cached across requests: a revoked grant or deactivated
/// account takes effect on the very next request.
///
/// Takes `&mut Request` only so the future stays `Send` (`Body` is not
/// `Sync`); the request is read, never modified.
async fn authenticate_content_request(
    state: &AppState,
    request: &mut Request,
) -> Result<ContentAuthentication, StatusCode> {
    let token = session_token(request)?;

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

    Ok(ContentAuthentication {
        session: Some(session),
        user,
        corpus,
    })
}

/// Authentication for content routes whose handlers only read the session,
/// user and [`AuthorizedCorpus`] (image manifest, blob, iid and events).
///
/// Identical to [`auth_middleware`] except that it does not load
/// [`UserPermissions`]: none of the path-specific RBAC/policy checks in
/// `auth_middleware` match `/api/v1/images/*`, and no image handler extracts
/// permissions. The one bounded difference is that an RBAC query failure can
/// no longer turn an image request into a 500.
pub async fn content_auth_middleware(
    State(state): State<AppState>,
    mut request: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    let auth = authenticate_content_request(&state, &mut request).await?;
    auth.insert_into(&mut request);
    Ok(next.run(request).await)
}

pub async fn auth_middleware(
    State(state): State<AppState>,
    mut request: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    let call = super::key::call(&state, &request);
    let auth = match call {
        Some(Ok(call)) => call.enter(&state).await,
        Some(Err(refusal)) => Err(refusal),
        None => Ok(authenticate_content_request(&state, &mut request).await?),
    };
    let auth = match auth {
        Ok(auth) => auth,
        // A program gets told why, since nobody can look over its shoulder.
        Err(refusal) => return Ok(refusal.into_response()),
    };
    let user = &auth.user;
    let corpus = &auth.corpus;

    let permissions = state
        .unit_of_work()
        .rbac
        .get_user_permissions(user.id)
        .await
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

    // Scanning is an administrative operation. The handlers leave out what
    // concerns libraries that the reader may not see.
    let path = request.uri().path();
    if path.starts_with("/api/v1/scan/") && !permissions.allows(LIBRARIES_SCAN)
    {
        return Err(StatusCode::FORBIDDEN);
    }
    // These work on the media of every library at once.
    let unscoped = path.starts_with("/api/v1/intelligence")
        || path.starts_with("/api/v1/lab");
    if unscoped
        && !state
            .unit_of_work()
            .content_access
            .can_read_all_libraries(user.id)
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    {
        return Err(StatusCode::FORBIDDEN);
    }
    if let Some(rest) = path.strip_prefix("/api/v1/libraries/")
        && let Some(id) = library_scope(rest)?
    {
        if !corpus.permits_library(ferrex_core::types::LibraryId(id)) {
            return Err(StatusCode::NOT_FOUND);
        }
        if rest.contains("/scans:") && !permissions.allows(LIBRARIES_SCAN) {
            return Err(StatusCode::FORBIDDEN);
        }
    }

    let peer = request.extensions().get::<ConnectInfo<SocketAddr>>();
    let session = auth.session.as_ref();
    let author = Author {
        // A key is no account. It has a name of its own.
        account: session.map(|_| user.id),
        name: session.is_none().then(|| user.display_name.clone()),
        device: session.and_then(|session| session.device_session_id),
        ..author_at(
            &state,
            request.headers(),
            peer.map(|ConnectInfo(peer)| peer.ip()),
        )
    };
    auth.insert_into(&mut request);
    request.extensions_mut().insert(author);
    request.extensions_mut().insert(permissions);

    Ok(next.run(request).await)
}

/// Library a `/api/v1/libraries/{id}/...` request is scoped to, read from the
/// raw segment after that prefix (`rest`). axum routes on the raw path but
/// percent-decodes `Path` params, so an encoded id would reach its handler as
/// a valid UUID while failing to parse here, skipping the library checks.
/// Such a segment is refused instead; a real id (a UUID or `indices`) never
/// contains '%', and without one the raw and decoded segments are identical.
fn library_scope(rest: &str) -> Result<Option<uuid::Uuid>, StatusCode> {
    let segment = rest.split('/').next().unwrap_or_default();
    if segment.contains('%') {
        return Err(StatusCode::NOT_FOUND);
    }
    Ok(uuid::Uuid::parse_str(segment).ok())
}

pub async fn optional_auth_middleware(
    State(state): State<AppState>,
    mut request: Request,
    next: Next,
) -> Response {
    if let Ok(token) = session_token(&request)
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

/// Lets those through who have what the route asks for.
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

    let route = request.extensions().get::<MatchedPath>();
    let needed = route
        .and_then(|route| {
            super::admin_route_policy::needed(request.method(), route.as_str())
        })
        .unwrap_or_default();
    if !needed.iter().any(|one| permissions.allows(one))
        && !permissions.has_role("admin")
    {
        let refusal = if needed.is_empty() {
            "Only an administrator may do this".to_string()
        } else {
            format!("This needs the permission {}", needed.join(" or "))
        };
        return (
            StatusCode::FORBIDDEN,
            axum::Json(ApiResponse::<()>::error(refusal)),
        )
            .into_response();
    }

    next.run(request).await
}

/// What a request signs in with: the header of an app, or the cookie of a
/// browser. If a proxy in front of us has a password of its own, a browser
/// sends that one in the same header.
fn session_token(request: &Request) -> Result<String, StatusCode> {
    let header = request.headers().get(header::AUTHORIZATION);
    let header = header.and_then(|header| header.to_str().ok());
    let bearer = header.and_then(|header| header.strip_prefix("Bearer "));
    bearer
        .map(str::to_owned)
        .or_else(|| super::browser::token(request))
        .ok_or(StatusCode::UNAUTHORIZED)
}

fn map_authentication_error_to_status(err: AuthenticationError) -> StatusCode {
    match err {
        AuthenticationError::InvalidCredentials
        | AuthenticationError::SecondFactorRequired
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
    fn library_scope_refuses_percent_encoded_ids() {
        let raw = "0193a1b2-0000-7000-8000-000000000001";
        let id = uuid::Uuid::parse_str(raw).unwrap();
        // Both decode to `raw`, which the handler's `Path<Uuid>` accepts.
        let dash_encoded = "0193a1b2%2D0000-7000-8000-000000000001";
        let digit_encoded = "%30193a1b2-0000-7000-8000-000000000001";

        assert_eq!(library_scope(&format!("{raw}/scans:pause")), Ok(Some(id)));
        assert_eq!(library_scope("indices/all"), Ok(None));
        assert_eq!(library_scope("not-a-uuid/media"), Ok(None));
        assert_eq!(
            library_scope(&format!("{dash_encoded}/scans:pause")),
            Err(StatusCode::NOT_FOUND)
        );
        assert_eq!(library_scope(digit_encoded), Err(StatusCode::NOT_FOUND));
    }

    #[test]
    fn full_scope_is_allowed() {
        ensure_full_session_scope(Some(&SessionScope::Full))
            .expect("full scope should pass");
        ensure_admin_scope(Some(&SessionScope::Full))
            .expect("full scope should pass");
    }
}
