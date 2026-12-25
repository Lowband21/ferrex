//! What each administrative route asks for, in one place.

use axum::http::Method;
use ferrex_console::{
    backup, day, health, jobs, libraries, log, machine, people, review, viewing,
};
use ferrex_core::{
    api::routes::v1::{admin, discovery},
    domain::users::rbac::permissions::*,
};
use ferrex_settings::wire as settings;

/// Permissions of which one is enough. The admin role needs none, and nobody
/// else gets to a route where the list is empty or that is missing here.
pub(super) fn needed(
    method: &Method,
    route: &str,
) -> Option<&'static [&'static str]> {
    Some(match (method, route) {
        (
            &Method::GET,
            admin::USERS | admin::USER_SESSIONS | admin::USER_CONTENT_ACCESS,
        ) => &[USERS_READ],
        // Nobody can look after accounts without seeing them.
        (&Method::GET, people::PEOPLE) => &[
            USERS_READ,
            USERS_CREATE,
            USERS_UPDATE,
            USERS_DELETE,
            USERS_MANAGE_ROLES,
        ],
        (&Method::POST, admin::USERS | people::PEOPLE) => &[USERS_CREATE],
        (&Method::PUT, admin::USER_ITEM)
        | (&Method::DELETE, admin::REVOKE_SESSION | people::DEVICE)
        | (&Method::POST, people::SIGN_OUT) => &[USERS_UPDATE],
        // It asks again for what is different.
        (&Method::PUT, people::PERSON) => &[USERS_UPDATE, USERS_MANAGE_ROLES],
        (&Method::DELETE, admin::USER_ITEM | people::PERSON) => &[USERS_DELETE],
        // Whoever decides what others may see can also widen their own view.
        (&Method::PUT, admin::USER_ROLES | admin::USER_CONTENT_ACCESS) => {
            &[USERS_MANAGE_ROLES]
        }
        (
            &Method::GET,
            admin::STATS
            | admin::playback::ACTIVITY
            | admin::playback::DEVICES
            | admin::playback::COVERAGE
            | admin::security::SETTINGS
            | admin::demo::STATUS
            | discovery::MODEL
            | discovery::BUDGET
            | settings::SETTINGS
            | settings::HISTORY
            | machine::MACHINE
            | viewing::HISTORY
            | viewing::STATISTICS,
        )
        | (&Method::POST, settings::CHECK) => &[SERVER_READ_SETTINGS],
        // Whoever starts jobs and backups has to see what became of them.
        (
            &Method::GET,
            health::HEALTH | jobs::JOBS | day::DAY | backup::BACKUPS,
        ) => &[SERVER_READ_SETTINGS, SERVER_MANAGE_TASKS],
        (
            &Method::PUT,
            admin::playback::LIMITS
            | admin::security::SETTINGS
            | discovery::MODEL
            | discovery::BUDGET
            | settings::SETTINGS,
        )
        | (&Method::POST, settings::UNDO) => &[SERVER_UPDATE_SETTINGS],
        (
            &Method::POST,
            admin::playback::TEST
            | admin::playback::STOP
            | admin::demo::RESET
            | admin::demo::RESIZE
            | health::LOOK_AGAIN
            | backup::BACKUPS
            | jobs::TRY_AGAIN
            | jobs::FORGET
            | jobs::RUN,
        ) => &[SERVER_MANAGE_TASKS],
        (&Method::GET, admin::CHANGES | log::LOG | log::REPORT) => {
            &[SERVER_READ_LOGS]
        }
        // Everybody has libraries:read. This also tells where the files are,
        // and who else sees them.
        (&Method::GET, libraries::LIBRARIES) => &[
            LIBRARIES_CREATE,
            LIBRARIES_UPDATE,
            LIBRARIES_DELETE,
            LIBRARIES_SCAN,
        ],
        (&Method::POST, libraries::LIBRARIES) => &[LIBRARIES_CREATE],
        (&Method::PUT, libraries::LIBRARY) => &[LIBRARIES_UPDATE],
        (&Method::DELETE, libraries::LIBRARY)
        | (&Method::POST, libraries::RESET) => &[LIBRARIES_DELETE],
        (&Method::POST, libraries::SCAN) => &[LIBRARIES_SCAN],
        // Whoever has a library scanned has to see what came of it.
        (
            &Method::GET,
            review::REVIEW
            | review::CASE
            | review::SEARCH
            | review::EFFECT
            | review::ART,
        ) => &[LIBRARIES_SCAN, LIBRARIES_UPDATE],
        (&Method::POST, review::DECIDE) => &[LIBRARIES_UPDATE],
        // To choose the folders of a library.
        (&Method::GET, admin::MEDIA_ROOT_BROWSER | libraries::FOLDERS) => {
            &[LIBRARIES_CREATE, LIBRARIES_UPDATE]
        }
        (&Method::GET, admin::dev::RESET_CHECK)
        | (
            &Method::POST,
            admin::dev::RESET_DATABASE | backup::START_FROM_NOTHING,
        ) => &[SERVER_RESET_DATABASE],
        // A backup holds everything there is, passwords and keys included. So
        // only administrators take one away, bring one in, delete or restore
        // one.
        (&Method::GET | &Method::DELETE, backup::BACKUP)
        | (&Method::POST, backup::UPLOAD | backup::RESTORE) => &[],
        (&Method::POST, admin::sessions::REGISTER)
        | (&Method::DELETE, admin::sessions::REMOVE) => &[],
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::routes::v1::admin_routes;
    use ferrex_console::page::RIGHTS;
    use ferrex_core::application::rbac_bootstrap::is_offered;
    use std::collections::HashMap;

    /// By the number of each route, what stands between `before` and the next
    /// quotation mark. Axum tells its routes only where it prints them.
    fn by_number<'a>(
        printed: &'a str,
        before: &str,
    ) -> HashMap<&'a str, &'a str> {
        let routes = printed.split("RouteId(").skip(1).map(|route| {
            let (number, rest) = route.split_once(')').unwrap();
            let (_, rest) = rest.split_once(before).unwrap();
            (number, rest.split_once('"').unwrap().0)
        });
        routes.collect()
    }

    #[test]
    fn no_administrative_route_is_missing_in_the_table() {
        let printed = format!("{:?}", admin_routes());
        let (routes, _) = printed.split_once("fallback_router").unwrap();
        let (methods, paths) = routes.split_once("node: Node").unwrap();
        let methods = by_number(methods, "allow_header: Bytes(b\"");
        let paths = by_number(paths, "\"");
        assert!(paths.values().any(|path| *path == health::HEALTH));
        let mut missing = Vec::new();
        for (number, path) in paths {
            // Every GET answers HEAD as well.
            for method in methods[number].split(',').filter(|m| *m != "HEAD") {
                if needed(&method.parse().unwrap(), path).is_none() {
                    missing.push(format!("{method} {path}"));
                }
            }
        }
        assert!(missing.is_empty(), "add them to the table: {missing:#?}");
    }

    #[test]
    fn the_console_opens_for_whoever_may_look_at_a_part_of_it() {
        for right in RIGHTS {
            assert!(is_offered(right), "nobody can be given {right}");
        }
        for page in [
            health::HEALTH,
            jobs::JOBS,
            log::LOG,
            libraries::LIBRARIES,
            review::REVIEW,
            people::PEOPLE,
            settings::SETTINGS,
            backup::BACKUPS,
            viewing::HISTORY,
        ] {
            for right in needed(&Method::GET, page).unwrap() {
                assert!(RIGHTS.contains(right), "{right} leads to {page}");
            }
        }
    }
}
