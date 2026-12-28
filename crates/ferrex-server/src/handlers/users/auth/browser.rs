//! Signing in with a browser.

use super::{
    handlers::{Peer, enter, go_on, whoever},
    middleware::ValidatedAuthSessionContext,
};
use crate::infra::{
    app_state::AppState,
    errors::{AppError, AppResult},
};
use axum::{
    Extension, Json,
    extract::{Request, State},
    http::{
        HeaderMap, HeaderValue, StatusCode,
        header::{COOKIE, SET_COOKIE, UPGRADE},
    },
    response::{IntoResponse, Response},
};
use chrono::Utc;
use ferrex_console::{
    access::Access,
    browser::{GO_ON, Login, OURS, Person},
};
use ferrex_core::{
    api::types::ApiResponse,
    domain::users::{
        auth::domain::services::TokenBundle, rbac::UserPermissions, user::User,
    },
};
use std::{
    collections::HashMap,
    sync::LazyLock,
    time::{Duration, Instant},
};
use tokio::sync::Mutex;
use uuid::Uuid;

/// Goes along with every request to the API.
const TOKEN: &str = "ferrex_session";
/// Goes only to the place where a sign-in is renewed.
const RENEWAL: &str = "ferrex_renewal";

/// What a cookie is called in the browser. One from HTTPS has a name of its
/// own: a browser neither sends it over plain HTTP nor lets it be replaced
/// there, so with the same name nobody could sign in over plain HTTP again.
fn named(name: &str, https: bool) -> String {
    let prefix = if https { "__Secure-" } else { "" };
    format!("{prefix}{name}")
}

/// Whether a request reached us over HTTPS, as far as we can know.
#[derive(Debug, Clone, Copy, Default)]
pub struct OverHttps(pub bool);

pub(super) type Https = Option<Extension<OverHttps>>;

pub(super) fn is_over(https: Https) -> bool {
    https.is_some_and(|Extension(OverHttps(https))| https)
}

/// Signs in, with cookies instead of tokens.
pub async fn login(
    State(state): State<AppState>,
    https: Https,
    peer: Peer,
    headers: HeaderMap,
    Json(login): Json<Login>,
) -> AppResult<Response> {
    require_ours(&headers)?;
    let from = whoever(&state, &headers, peer);
    let (username, password) = (&login.username, &login.password);
    let tokens = enter(
        &state,
        &from,
        username,
        password,
        login.two_factor_code.as_deref(),
    )
    .await?;
    let person = known(&state, tokens.user_id).await?;
    Ok(welcome(signed_in(https, &tokens), person))
}

/// What a browser got for a renewal.
#[derive(Clone)]
struct Renewed {
    at: Instant,
    account: Uuid,
    session: Uuid,
    cookies: HeaderMap,
}

/// Sign-ins that were just renewed, by the renewal that was used up.
///
/// It works only once, and once the new sign-in is in use, using it again
/// looks like a theft. But several pages of a browser notice at the same
/// moment that their sign-in has run out. So whoever comes again with the same
/// renewal soon gets what the first one got. Not for long: a thief could keep
/// up with a sign-in this way, and nobody would notice.
static RENEWED: LazyLock<Mutex<HashMap<String, Renewed>>> =
    LazyLock::new(Mutex::default);
const SOON: Duration = Duration::from_secs(60);

/// What came of this renewal, unless that is too long ago.
fn again(
    renewed: &mut HashMap<String, Renewed>,
    renewal: &str,
    now: Instant,
) -> Option<Renewed> {
    renewed.retain(|_, one| now.duration_since(one.at) < SOON);
    renewed.get(renewal).cloned()
}

/// Renews a sign-in that has run out.
pub async fn renew(
    State(state): State<AppState>,
    https: Https,
    peer: Peer,
    headers: HeaderMap,
) -> AppResult<Response> {
    require_ours(&headers)?;
    let renewal = cookie(&headers, &named(RENEWAL, is_over(https)))
        .ok_or_else(|| AppError::unauthorized("Nobody is signed in"))?;
    let mut renewed = RENEWED.lock().await;
    let cached = again(&mut renewed, &renewal, Instant::now());
    let repeated = cached.is_some();
    let one = match cached {
        Some(one) => one,
        None => {
            // A refusal can arrive when somebody has signed in again. So it
            // leaves the cookies alone, whatever they are by then.
            let from = whoever(&state, &headers, peer);
            let tokens = go_on(&state, &from, &renewal).await?;
            let one = Renewed {
                at: Instant::now(),
                account: tokens.user_id,
                session: tokens.session_record_id,
                cookies: signed_in(https, &tokens),
            };
            renewed.insert(renewal, one.clone());
            one
        }
    };
    drop(renewed);
    if repeated {
        // A sign-out or change of factors also retires the short retry
        // window. Never welcome the browser with a revoked session.
        let session = state
            .auth_service()
            .find_session_by_id(one.session)
            .await
            .map_err(super::handlers::map_auth_error)?;
        if !session.is_some_and(|s| {
            s.user_id == one.account && !s.revoked && s.expires_at > Utc::now()
        }) {
            return Err(AppError::unauthorized("This sign-in has ended"));
        }
    }
    // Whatever goes wrong now, the browser needs the new cookies. The old
    // ones are used up.
    Ok(match known(&state, one.account).await {
        Ok(person) => welcome(one.cookies, person),
        Err(error) => (one.cookies, error).into_response(),
    })
}

fn welcome(cookies: HeaderMap, person: Person) -> Response {
    (cookies, Json(ApiResponse::success(person))).into_response()
}

/// Tells who is signed in.
pub async fn who(
    Extension(user): Extension<User>,
    Extension(rights): Extension<UserPermissions>,
) -> Json<ApiResponse<Person>> {
    Json(ApiResponse::success(person(&user, &rights)))
}

/// Signs out this browser. Other devices stay signed in.
pub async fn leave(
    State(state): State<AppState>,
    https: Https,
    Extension(user): Extension<User>,
    Extension(session): Extension<ValidatedAuthSessionContext>,
) -> AppResult<Response> {
    state
        .auth_facade()
        .logout_device(user.id, session.session_id)
        .await
        .map_err(crate::handlers::users::map_auth_facade_error)?;
    Ok((StatusCode::NO_CONTENT, signed_out(https)).into_response())
}

fn person(user: &User, rights: &UserPermissions) -> Person {
    Person {
        name: user.display_name.clone(),
        access: Access::new(
            rights.has_role("admin"),
            rights.granted_permissions(),
        ),
    }
}

async fn known(state: &AppState, id: Uuid) -> AppResult<Person> {
    let work = state.unit_of_work();
    let user = work.users.get_user_by_id(id).await?;
    let user = user.ok_or_else(|| AppError::unauthorized("Unknown account"))?;
    let rights = work.rbac.get_user_permissions(id).await?;
    Ok(person(&user, &rights))
}

pub(super) fn signed_in(https: Https, tokens: &TokenBundle) -> HeaderMap {
    let left = |until: chrono::DateTime<Utc>| {
        (until - Utc::now()).num_seconds().max(0)
    };
    let (token, renewal) = (&tokens.session_token, &tokens.refresh_token);
    cookies(
        https,
        (token.as_str(), left(token.expires_at())),
        (renewal.as_str(), left(renewal.expires_at())),
    )
}

fn signed_out(https: Https) -> HeaderMap {
    cookies(https, ("", 0), ("", 0))
}

/// Cookies that no script can read and no page of another site can send.
fn cookies(
    https: Https,
    token: (&str, i64),
    renewal: (&str, i64),
) -> HeaderMap {
    // Over plain HTTP, as in most homes, a browser refuses secure cookies.
    let https = is_over(https);
    let secure = if https { "; Secure" } else { "" };
    let mut headers = HeaderMap::new();
    for (name, path, (value, seconds)) in
        [(TOKEN, "/api/v1", token), (RENEWAL, GO_ON, renewal)]
    {
        let name = named(name, https);
        let cookie = format!(
            "{name}={value}; Path={path}; Max-Age={seconds}; HttpOnly; \
             SameSite=Strict{secure}"
        );
        if let Ok(cookie) = HeaderValue::from_str(&cookie) {
            headers.append(SET_COOKIE, cookie);
        }
    }
    headers
}

/// The token of a browser, if the request may use it.
pub(super) fn token(request: &Request) -> Option<String> {
    let headers = request.headers();
    let reads = request.method().is_safe() && !headers.contains_key(UPGRADE);
    let allowed = reads || headers.contains_key(OURS);
    let https = request.extensions().get::<OverHttps>();
    let name = named(TOKEN, https.is_some_and(|OverHttps(https)| *https));
    allowed.then(|| cookie(headers, &name)).flatten()
}

pub(super) fn require_ours(headers: &HeaderMap) -> AppResult<()> {
    if headers.contains_key(OURS) {
        return Ok(());
    }
    Err(AppError::forbidden(format!("The header {OURS} is missing")))
}

pub(super) fn cookie(headers: &HeaderMap, wanted: &str) -> Option<String> {
    let all = headers.get_all(COOKIE).iter();
    let mut all = all.filter_map(|one| one.to_str().ok());
    all.find_map(|line| {
        let mut pairs = line.split(';').filter_map(|one| one.split_once('='));
        let found = pairs.find(|(name, _)| name.trim() == wanted);
        found.map(|(_, value)| value.trim().to_owned())
    })
    .filter(|value| !value.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, http::Method};

    fn request(method: Method, more: &[(&str, &str)]) -> Request {
        let mut request = Request::builder().method(method);
        let cookies = "theme=dark; ferrex_session=abc; other=1";
        request = request.header(COOKIE, cookies);
        for (name, value) in more {
            request = request.header(*name, *value);
        }
        request.body(Body::empty()).unwrap()
    }

    #[test]
    fn another_page_cannot_change_anything_with_our_cookie() {
        let ours = [(OURS, "1")];
        let found = |request| token(&request).is_some();
        assert!(found(request(Method::GET, &[])));
        assert!(!found(request(Method::POST, &[])));
        assert!(!found(request(Method::DELETE, &[])));
        assert!(found(request(Method::POST, &ours)));
        // A connection that stays open can change things later.
        let upgrade = [("upgrade", "websocket")];
        assert!(!found(request(Method::GET, &upgrade)));
    }

    #[test]
    fn what_came_of_a_renewal_is_forgotten_soon() {
        let at = Instant::now();
        let one = Renewed {
            at,
            account: Uuid::nil(),
            session: Uuid::nil(),
            cookies: HeaderMap::new(),
        };
        let mut renewed = HashMap::from([("old".to_owned(), one)]);
        let still = at + SOON - Duration::from_secs(1);
        assert!(again(&mut renewed, "old", still).is_some());
        assert!(again(&mut renewed, "old", at + SOON).is_none());
    }

    #[test]
    fn a_sign_in_over_https_does_not_stand_in_the_way_of_one_without() {
        let both = "ferrex_session=plain; __Secure-ferrex_session=secret";
        for (https, expected) in [(false, "plain"), (true, "secret")] {
            let mut request = request(Method::GET, &[]);
            let cookies = HeaderValue::from_static(both);
            request.headers_mut().insert(COOKIE, cookies);
            request.extensions_mut().insert(OverHttps(https));
            assert_eq!(token(&request).as_deref(), Some(expected));
        }
        let over = |https| Some(Extension(OverHttps(https)));
        let names = |https| {
            let made = cookies(over(https), ("a", 60), ("b", 600));
            let made = made.get_all(SET_COOKIE).iter();
            made.map(|one| one.to_str().unwrap().split('=').next())
                .map(|name| name.unwrap().to_owned())
                .collect::<Vec<_>>()
        };
        assert_eq!(names(false), ["ferrex_session", "ferrex_renewal"]);
        let secure = ["__Secure-ferrex_session", "__Secure-ferrex_renewal"];
        assert_eq!(names(true), secure);
    }

    #[test]
    fn cookies_are_kept_from_scripts_and_other_sites() {
        for https in [true, false] {
            let over = Some(Extension(OverHttps(https)));
            let made = cookies(over, ("a", 60), ("b", 600));
            let made: Vec<_> = made.get_all(SET_COOKIE).iter().collect();
            assert_eq!(made.len(), 2);
            for cookie in made {
                let cookie = cookie.to_str().unwrap();
                assert!(cookie.contains("; HttpOnly; SameSite=Strict"));
                assert_eq!(cookie.ends_with("; Secure"), https);
            }
        }
    }
}
