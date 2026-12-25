//! Programs that come with a key instead of a sign-in.
//!
//! A key is no person. It opens what its level says, and nothing that belongs
//! to somebody, such as what they watch or collect. The administrator who
//! made it stands behind it: a program never sees more than they do, and is
//! refused as soon as they are no administrator any more.

use super::middleware::ContentAuthentication;
use crate::infra::{
    app_state::AppState,
    connections::keys::{self, Given, Key, Use},
    errors::{AppError, AppResult},
    middleware::attempts,
};
use axum::{
    extract::{MatchedPath, Request},
    http::Method,
};
use chrono::Utc;
use ferrex_console::{
    backup,
    connections::{KEY, KEYS, May},
    health, jobs, machine,
};
use ferrex_core::{
    api::routes::v1::{
        admin, catalog, folders, libraries, roles, scan, transcripts, users,
    },
    domain::users::user::User,
};
use tracing::info;

/// A request of a program whose key opens what it asks for.
pub(super) struct Call {
    key: Key,
    method: Method,
    route: String,
}

/// Looks at the key of a request, if it has one.
pub(super) fn call(
    state: &AppState,
    request: &Request,
) -> Option<AppResult<Call>> {
    let Given(given) = request.extensions().get()?;
    let connections = state.connections();
    let Some((id, key)) = connections.find_key(given) else {
        let why = "This key is not known here. It may have been revoked";
        return Some(Err(AppError::unauthorized(why)));
    };
    let trusted_proxy = state.config().security.trust_proxy_headers;
    let how = Use {
        at: Utc::now(),
        from: attempts::address(request, trusted_proxy),
        by: keys::program(request.headers()),
    };
    connections.key_was_used(&id, how);
    let method = request.method().clone();
    let route = request.extensions().get::<MatchedPath>();
    let route = route.map_or("", MatchedPath::as_str).to_owned();
    if !opens(key.may, &method, &route) {
        return Some(Err(AppError::forbidden(refusal(key.may))));
    }
    Some(Ok(Call { key, method, route }))
}

impl Call {
    /// Goes on in the place of whoever stands behind the key, under the name
    /// of the key.
    pub(super) async fn enter(
        self,
        state: &AppState,
    ) -> AppResult<ContentAuthentication> {
        let postgres = state.postgres();
        let all = keys::administrators(postgres.pool()).await?;
        let Some(id) = self.key.stands(&all) else {
            return Err(AppError::forbidden(
                "This key does not work any more, because whoever made it is \
                 no administrator now. Make a new one",
            ));
        };
        let work = state.unit_of_work();
        let user = work.users.get_user_by_id(id).await?;
        let user = user.ok_or_else(|| {
            AppError::forbidden("Nobody stands behind this key any more")
        })?;
        let corpus = work.content_access.resolve_corpus(id).await?;
        let name = format!("{} (key)", self.key.name);
        if !self.method.is_safe() {
            info!(
                by = name,
                "a program asks for {} {}", self.method, self.route
            );
        }
        let user = User {
            username: name.clone(),
            display_name: name,
            ..user
        };
        Ok(ContentAuthentication {
            session: None,
            user,
            corpus,
        })
    }
}

/// What a key opens, by the router's template. A new route stays closed until
/// somebody adds it here, except for administration, which is open to keys
/// that open everything.
fn opens(may: May, method: &Method, route: &str) -> bool {
    let looks = *method == Method::GET
        && matches!(
            route,
            health::HEALTH
                | machine::MACHINE
                | jobs::JOBS
                | backup::BACKUPS
                | admin::STATS
                | admin::playback::ACTIVITY
                | libraries::COLLECTION
                | libraries::ITEM
                | libraries::scans::ACTIVE
                | libraries::scans::RUN_STATUS
                | scan::ACTIVE
                | scan::HISTORY
                | scan::PROGRESS
                | scan::METRICS
        );
    let scans = *method == Method::POST
        && matches!(
            route,
            libraries::scans::START
                | libraries::scans::PAUSE
                | libraries::scans::RESUME
                | libraries::scans::CANCEL
        );
    match may {
        May::Look => looks,
        May::Scan => looks || scans,
        May::Everything => administers(route),
        May::Unknown => false,
    }
}

fn administers(route: &str) -> bool {
    // Whoever finds a key must not be able to make another one that nobody
    // knows of, sign in on somebody's device, or erase the server. A backup
    // brings the keys that were good when it was made, and one from elsewhere
    // brings any. A stream would go on after the key was revoked.
    let closed = matches!(
        route,
        KEYS | KEY
            | admin::sessions::REGISTER
            | admin::sessions::REMOVE
            | admin::dev::RESET_DATABASE
            | backup::START_FROM_NOTHING
            | backup::RESTORE
            | backup::UPLOAD
            | scan::PROGRESS_STREAM
    );
    let below = ["/api/v1/admin/", "/api/v1/libraries", "/api/v1/scan/"];
    let open = below.iter().any(|start| route.starts_with(start))
        || matches!(
            route,
            catalog::LIBRARIES
                | catalog::MANAGE
                | catalog::MEMBERSHIP
                | catalog::SCAN
                | folders::INVENTORY
                | folders::PROGRESS
                | roles::LIST
                | roles::PERMISSIONS
                | roles::USER_PERMISSIONS
                | roles::USER_ROLES
                | roles::OVERRIDE_PERMISSION
                | transcripts::REFRESH
                | users::COLLECTION
                | users::ITEM
        );
    open && !closed
}

fn refusal(may: May) -> &'static str {
    match may {
        May::Look => "This key may only look at the state of the server",
        May::Scan => {
            "This key may only look at the state of the server and have \
             libraries scanned"
        }
        May::Everything | May::Unknown => {
            "No key may do this. Sign in with an account"
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ferrex_core::api::routes::v1::{home, stream, watch};
    use ferrex_settings::wire;

    #[test]
    fn a_level_opens_what_it_says_and_no_more() {
        type M = Method;
        let look = |method: &M, route: &str| opens(May::Look, method, route);
        let scan = |method: &M, route: &str| opens(May::Scan, method, route);
        let every =
            |method: &M, route: &str| opens(May::Everything, method, route);
        let (get, post) = (&Method::GET, &Method::POST);

        assert!(look(get, health::HEALTH) && every(get, health::HEALTH));
        assert!(!look(post, health::LOOK_AGAIN));
        assert!(scan(post, libraries::scans::START));
        assert!(!look(post, libraries::scans::START));
        // Keys and passwords are in both of these.
        for secret in [wire::SETTINGS, backup::BACKUP] {
            assert!(every(get, secret));
            assert!(!look(get, secret) && !scan(get, secret), "{secret}");
        }
        for (method, change) in [
            (post, backup::BACKUPS),
            (post, libraries::COLLECTION),
            (&Method::DELETE, libraries::ITEM),
            (&Method::PUT, admin::USER_ROLES),
        ] {
            assert!(every(method, change), "{change}");
            assert!(!scan(method, change), "{change}");
        }
        for (method, personal) in [
            (post, KEYS),
            (&Method::DELETE, KEY),
            (post, admin::sessions::REGISTER),
            (post, admin::dev::RESET_DATABASE),
            (post, backup::START_FROM_NOTHING),
            (post, backup::RESTORE),
            (post, backup::UPLOAD),
            (get, home::ROOT),
            (get, watch::STATE),
            (get, users::CURRENT),
            (&Method::PUT, users::CHANGE_PASSWORD),
            (post, stream::PLAYBACK),
            (get, ""),
        ] {
            assert!(!every(method, personal), "{personal}");
        }
    }
}
