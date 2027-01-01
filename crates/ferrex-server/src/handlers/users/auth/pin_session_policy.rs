use axum::http::Method;
use ferrex_core::api::routes::v1;

/// Viewing and playback routes only. Match the router's template and method,
/// so new routes and mutations on an existing path stay password-only.
pub(super) fn permits(method: &Method, route: &str) -> bool {
    if *method == Method::GET {
        matches!(
            route,
            "/api/v1/live/guide"
                | "/api/v1/live/recordings"
                | "/api/v1/remote"
                | v1::users::CURRENT
                | v1::users::CURRENT_PREFERENCES
                | v1::users::LOOK
                | v1::users::LOOK_PICTURE
                | v1::roles::MY_PERMISSIONS
                | "/api/v1/users/me/content-access"
                | v1::catalog::LIBRARIES
                | v1::catalog::RESOURCE
                | v1::catalog::LISTEN
                | v1::catalog::ARTWORK
                | v1::story::SOURCE
                | v1::story::READ_ANCHOR
                | v1::story::REEL
                | v1::native::CAPABILITIES
                | v1::home::ROOT
                | v1::libraries::COLLECTION
                | v1::libraries::ITEM
                | v1::libraries::MEDIA
                | v1::libraries::DISCOVERY
                | v1::libraries::INDEX_CAPABILITIES
                | v1::libraries::SORTED_INDICES
                | v1::libraries::movie_batches::COLLECTION
                | v1::libraries::movie_batches::ITEM
                | v1::libraries::series_bundles::COLLECTION
                | v1::libraries::series_bundles::ITEM
                | v1::collections::COLLECTION
                | v1::collections::ITEM
                | v1::collections::ITEMS
                | v1::collections::AUTHORING_CAPABILITIES
                | v1::collections::AUTHORING_MEMBERS
                | v1::collections::AUTHORING
                | v1::shelves::PLACEMENTS
                | v1::watch::STATE
                | v1::watch::CONTINUE
                | v1::watch::SERIES_STATE
                | v1::watch::SEASON_STATE
                | v1::watch::SERIES_NEXT
                | v1::media::item::PROGRESS
                | v1::media::item::IS_COMPLETED
                | v1::media::item::TRAILERS
                | v1::media::item::FROM
                | v1::images::IID_ITEM
                | v1::images::BLOB_ITEM
                | v1::images::EVENTS
                | v1::stream::PLAYBACK_TICKET
        )
    } else if *method == Method::POST {
        matches!(
            route,
            "/api/v1/live/screens"
                | "/api/v1/live/screens/{id}"
                | "/api/v1/users/me/content-access/verify"
                | v1::catalog::PAGE
                | v1::catalog::GRID
                | v1::catalog::DISCOVERY
                | v1::catalog::PLAYLISTS
                | v1::catalog::CHANGES
                | v1::catalog::CHILDREN
                | v1::catalog::DETAIL
                | v1::catalog::OPEN
                | v1::catalog::POSITION
                | v1::story::COVERAGE
                | v1::story::ANCHOR
                | v1::story::EXCHANGE
                | v1::story::PLACES
                | v1::story::STILL
                | v1::story::RECOVER
                | v1::story::CONTEXT
                | v1::story::PREVIEW
                | v1::story::THREADS
                | v1::story::TOGETHER
                | v1::home::READ_ROWS
                | v1::libraries::ALL_INDICES
                | v1::libraries::FILTERED_INDICES
                | v1::libraries::movie_batches::SYNC
                | v1::libraries::movie_batches::FETCH
                | v1::libraries::series_bundles::SYNC
                | v1::libraries::series_bundles::FETCH
                | v1::media::RESOLVE_CARDS
                | v1::media::RESOLVE_REFERENCES
                | v1::media::QUERY
                | v1::media::SEARCH
                | v1::discovery::CONNECTIONS
                | v1::images::MANIFEST
                | v1::watch::UPDATE_PROGRESS
                | v1::watch::MOVIE_WATCHED
                | v1::watch::EPISODE_WATCHED
                | v1::watch::SERIES_WATCHED
                | v1::media::item::COMPLETE
                | v1::stream::REPORT_PROGRESS
                | v1::stream::PLAYBACK
                | v1::auth::LOGOUT
        )
    } else if *method == Method::PUT {
        // Of the preferences, the handler lets PIN sessions write only the
        // subtitle mode.
        matches!(route, v1::users::CURRENT_PREFERENCES | v1::users::LOOK)
    } else if *method == Method::DELETE {
        matches!(
            route,
            "/api/v1/live/screens/{id}"
                | v1::watch::CLEAR_PROGRESS
                | v1::stream::PLAYBACK_ITEM
                | v1::watch::MOVIE_WATCHED
                | v1::watch::EPISODE_WATCHED
                | v1::watch::SERIES_WATCHED
        )
    } else {
        false
    }
}

#[cfg(test)]
mod scan_recovery_tests {
    use super::*;

    #[test]
    fn pin_sessions_can_read_connections_but_not_write_interests() {
        assert!(permits(&Method::POST, v1::discovery::CONNECTIONS));
        assert!(!permits(&Method::POST, v1::discovery::INTERESTS));
        assert!(!permits(&Method::GET, v1::discovery::CONNECTIONS));
    }

    #[test]
    fn pin_viewing_may_open_and_save_but_cannot_change_a_library() {
        for path in [
            v1::catalog::LIBRARIES,
            v1::catalog::ARTWORK,
            v1::catalog::RESOURCE,
            v1::catalog::LISTEN,
        ] {
            assert!(permits(&Method::GET, path));
        }
        for path in [
            v1::catalog::PAGE,
            v1::catalog::GRID,
            v1::catalog::DISCOVERY,
            v1::catalog::PLAYLISTS,
            v1::catalog::DETAIL,
            v1::catalog::OPEN,
            v1::catalog::POSITION,
        ] {
            assert!(permits(&Method::POST, path));
        }
        for path in [
            v1::catalog::LIBRARIES,
            v1::catalog::MANAGE,
            v1::catalog::SCAN,
            v1::catalog::OFFLINE,
            v1::catalog::OFFLINE_EVENT,
            v1::catalog::PROFILE_OPEN,
            v1::catalog::PROFILE_PERMIT,
            v1::catalog::PROFILE_EVENT,
        ] {
            assert!(!permits(&Method::POST, path));
        }
        assert!(!permits(&Method::GET, v1::catalog::PROFILE_FILE));
        assert!(!permits(&Method::PUT, v1::catalog::MEMBERSHIP));
    }

    #[test]
    fn pin_viewing_has_the_look_of_the_account() {
        assert!(permits(&Method::GET, v1::users::LOOK));
        assert!(permits(&Method::GET, v1::users::LOOK_PICTURE));
        assert!(permits(&Method::PUT, v1::users::LOOK));
        assert!(!permits(&Method::PUT, v1::users::CURRENT));
    }

    #[test]
    fn pin_viewing_hears_of_trailers_and_sources() {
        assert!(permits(&Method::GET, v1::media::item::TRAILERS));
        assert!(permits(&Method::GET, v1::media::item::FROM));
    }

    #[test]
    fn recovery_and_replay_remain_password_only_administration() {
        for path in [
            v1::libraries::scans::RECOVERY_CAPABILITIES,
            v1::libraries::scans::ACTIVE,
            v1::libraries::scans::RUN_STATUS,
            v1::libraries::scans::START_COMMAND,
        ] {
            assert!(
                !permits(&Method::GET, path),
                "PIN viewing session must not administer scans: {path}"
            );
        }
        assert!(!permits(&Method::POST, v1::libraries::scans::START));
    }
}
