use axum::{
    Router, middleware,
    routing::{get, post, put},
};

use ferrex_console::{
    backup, browser, connections, day, health, jobs, libraries, log, machine,
    origins, people, review, shares, viewing,
};
use ferrex_core::api::routes::v1;
use ferrex_core::api::routes::v1::admin::MEDIA_ROOT_BROWSER;
use ferrex_settings::wire;

#[cfg(feature = "demo")]
use crate::handlers::admin::demo_handlers;
use crate::handlers::discovery;
use crate::handlers::media::collections as collection_media_handlers;
use crate::handlers::stream::stream_handlers;
use crate::handlers::users::admin_user_management;
use crate::handlers::users::{
    admin_handlers, auth, role_handlers, security_settings_handlers,
    setup::{
        claim::{confirm_secure_claim, start_secure_claim},
        {check_setup_status, create_initial_admin},
    },
    user_handlers, user_management, watch_status_handlers,
};
use crate::handlers::{
    channels, collections, connections as media_connections, live_collections,
    plays_from, semantic_discovery, sharing, trailers,
};
use crate::{
    handlers::{
        admin::{
            backup as admin_backup, connections as admin_connections,
            dev_handlers, health as admin_health, jobs as admin_jobs,
            libraries as admin_libraries, log as admin_log,
            machine as admin_machine, media_root,
            origins::{self as admin_origins, catalogue as admin_catalogue},
            people as admin_people, playback_markers as admin_markers,
            review as admin_review, settings as admin_settings,
            shares as admin_shares, viewing as admin_viewing,
        },
        handle_websocket::websocket_handler,
        intelligence as intelligence_handlers,
        media::{
            handle_image::{
                get_image_blob_handler, get_image_iid_handler,
                image_events_sse_handler, post_image_manifest_handler,
            },
            handle_library::{
                create_library_handler, delete_library_handler,
                get_libraries_with_media_handler, get_library_handler,
                get_library_media_handler, get_library_sorted_indices_handler,
                post_library_filtered_indices_handler, reset_library_handler,
                update_library_handler,
            },
            handle_movie_batches::{
                get_movie_reference_batch_bundle_handler,
                get_movie_reference_batch_handler,
                post_movie_reference_batch_fetch_handler,
                post_movie_reference_batch_sync_handler,
            },
            handle_search::{global_search_handler, query_media_handler},
            handle_series_bundles::{
                get_series_bundle_bundle_handler, get_series_bundle_handler,
                post_series_bundle_fetch_handler,
                post_series_bundle_sync_handler,
            },
        },
        scan::handle_scan::{
            active_scans_handler, cancel_scan_handler, latest_progress_handler,
            media_events_sse_handler, pause_scan_handler,
            purge_transcript_handler, rebuild_transcript_handler,
            refresh_transcript_handler, resume_scan_handler,
            scan_config_handler, scan_events_handler, scan_history_handler,
            scan_metrics_handler, scan_progress_sse_handler,
            start_scan_handler,
        },
    },
    infra::{
        app_state::AppState,
        author::to_the_end,
        middleware::{api_compression_layer, playlist_compression_layer},
        scan::folder_inventory::{get_folder_inventory, get_scan_progress},
    },
};

/// Create all v1 API routes
pub fn create_v1_router(state: AppState) -> Router<AppState> {
    crate::handlers::artwork::start_cleanup(&state);
    // Combine all routes
    Router::new()
        .merge(auth::tv_authorization::public_routes())
        .merge(auth::oidc::routes())
        // A presentation ticket, checked against its parent on every read.
        .route(
            "/api/v1/live/screens/{id}/{asset}",
            get(crate::handlers::broadcast::delivery),
        )
        // Public authentication endpoints
        .route(v1::auth::REGISTER, post(auth::handlers::register))
        .route(v1::auth::LOGIN, post(auth::handlers::login))
        .route(v1::auth::REFRESH, post(auth::handlers::refresh))
        .route(browser::LOGIN, post(auth::browser::login))
        .route(browser::GO_ON, post(auth::browser::renew))
        // Device authentication endpoints
        .route(
            v1::auth::device::LOGIN,
            post(auth::device_handlers::device_login),
        )
        .route(
            v1::auth::device::PIN_LOGIN,
            post(auth::device_handlers::pin_login),
        )
        .route(
            v1::auth::device::PIN_CHALLENGE,
            post(auth::device_handlers::pin_challenge),
        )
        .route(
            v1::auth::device::KNOWN_USERS,
            post(auth::device_handlers::known_device_profiles),
        )
        // Public setup endpoints (for first-run)
        .route(v1::setup::STATUS, get(check_setup_status))
        .route(v1::setup::CREATE_ADMIN, post(create_initial_admin))
        .route(v1::setup::CLAIM_START, post(start_secure_claim))
        .route(v1::setup::CLAIM_CONFIRM, post(confirm_secure_claim))
        // Another server is known by the key of its connection
        .merge(crate::handlers::peer::routes())
        // A connected program comes with a key of its own
        .route(connections::EVENTS, post(admin_connections::hear))
        .route(
            v1::stream::PLAY,
            get(stream_handlers::stream_with_progress_handler)
                .layer(playlist_compression_layer()),
        )
        //
        // gzip is route-scoped: only these two groups carry large JSON /
        // FlatBuffers bodies (indices, Home, home rows). The layer wraps the
        // whole group, outside the companion JSON rewrite and every auth
        // route_layer. Films, images and public auth stay identity.
        .merge(
            create_libraries_routes(state.clone())
                .layer(api_compression_layer()),
        )
        .merge(create_scan_routes(state.clone()))
        .merge(create_image_routes(state.clone()))
        .merge(crate::handlers::catalog::routes(state.clone()))
        .merge(crate::handlers::story::routes(state.clone()))
        // Merge protected routes
        .merge(
            Router::new()
                .route("/api/v1/remote", get(crate::infra::remote::upgrade))
                .route_layer(middleware::from_fn_with_state(
                    state.clone(),
                    auth::middleware::remote_auth_middleware,
                )),
        )
        .merge(
            create_protected_routes(state.clone())
                .layer(api_compression_layer()),
        )
        // Merge admin routes
        .merge(create_admin_routes(state.clone()))
        // Merge role routes
        .merge(create_role_routes(state))
}

/// Create protected routes that require authentication
fn create_protected_routes(state: AppState) -> Router<AppState> {
    Router::new()
        .merge(crate::handlers::companion::routes(state.clone()))
        .merge(auth::tv_authorization::protected_routes())
        .merge(auth::security::routes())
        // Auth endpoints
        .route(v1::auth::LOGOUT, post(auth::handlers::logout))
        .route(
            browser::SESSION,
            get(auth::browser::who).delete(auth::browser::leave),
        )
        .route("/api/v1/auth/logout-everywhere", post(auth::handlers::logout_everywhere))
        .route(v1::auth::device::ENROLLMENT, get(auth::device_enrollment::status).post(auth::device_enrollment::enroll))
        .route(v1::auth::device::ENROLLMENT_CHALLENGE, post(auth::device_enrollment::challenge))
        // Device authentication management
        .route(
            v1::auth::device::SET_PIN,
            post(auth::device_handlers::set_device_pin),
        )
        .route(
            v1::auth::device::CHANGE_PIN,
            post(auth::device_handlers::change_device_pin),
        )
        .route(
            v1::auth::device::REMOVE_PIN,
            post(auth::device_handlers::remove_device_pin),
        )
        .route(
            v1::auth::device::LIST,
            get(auth::device_handlers::list_user_devices).patch(auth::device_handlers::rename_device),
        )
        .route(
            v1::auth::device::REVOKE,
            post(auth::device_handlers::revoke_device),
        )
        .route(
            v1::auth::device::REMOVE,
            post(auth::device_handlers::remove_device),
        )
        .route(
            v1::auth::device::STATUS,
            get(auth::device_handlers::check_device_status),
        )
        // Device trust validation endpoints
        .route(
            v1::auth::device::VALIDATE_TRUST,
            get(auth::device_validation::validate_device_trust),
        )
        .route(
            v1::auth::device::REVOKE_TRUST,
            post(auth::device_handlers::revoke_device),
        )
        .route(
            v1::auth::device::LIST_TRUSTED,
            get(auth::device_validation::list_trusted_devices),
        )
        .route(
            v1::auth::device::EXTEND_TRUST,
            post(auth::device_validation::extend_device_trust),
        )
        .route("/api/v1/users/me/content-access", get(crate::handlers::users::content_access::current_snapshot))
        .route("/api/v1/users/me/content-access/verify", post(crate::handlers::users::content_access::verify_snapshot))
        // User endpoints
        //
        .route(
            v1::users::CURRENT,
            get(auth::handlers::get_current_user)
                .put(user_handlers::update_current_user_handler),
        )
        .route(
            v1::users::sessions::COLLECTION,
            get(crate::handlers::users::session_handlers::get_user_sessions_handler),
        )
        .route(
            v1::users::sessions::ITEM,
            axum::routing::delete(crate::handlers::users::session_handlers::delete_session_handler),
        )
        .route(
            v1::users::CHANGE_PASSWORD,
            put(user_handlers::change_password_handler),
        )
        // User preferences endpoint (for current user)
        .route(
            v1::users::CURRENT_PREFERENCES,
            put(auth::user_preferences::update_preferences),
        )
        .route(
            v1::users::CURRENT_PREFERENCES,
            get(auth::user_preferences::get_preferences),
        )
        .route(
            v1::users::LOOK,
            get(auth::look::get_look).put(auth::look::set_look),
        )
        .route(v1::users::LOOK_PICTURE, get(auth::look::get_picture))
        // User list endpoint (authenticated)
        .route(
            v1::users::LIST_AUTH,
            get(user_handlers::list_users_authenticated_handler),
        )
        // User management endpoints (admin)
        .route(v1::users::COLLECTION, get(user_management::list_users))
        .route(v1::users::COLLECTION, post(user_management::create_user))
        .route(v1::users::ITEM, put(user_management::update_user))
        .route(
            v1::users::ITEM,
            axum::routing::delete(user_management::delete_user),
        )
        // Discovery endpoints
        //
        .route(v1::discovery::EXPLORE, get(discovery::get_explore_handler))
        .route(v1::discovery::RESUME, get(discovery::get_resume_handler))
        .route(v1::sharing::USERS, get(sharing::users))
        .route(v1::sharing::COLLECTION, get(sharing::collection).put(sharing::set_collection))
        .route(v1::sharing::CHANNEL, get(sharing::channel).put(sharing::set_channel))
        .route(ferrex_core::api::types::collections::LISTENING_PATH, post(sharing::listening))
        .route(v1::sharing::PLAYLIST, get(sharing::playlist).put(sharing::set_playlist))
        .merge(crate::handlers::broadcast::routes())
        // Optional channel endpoints, behind the same authentication layer.
        .route("/api/v1/channels", get(channels::list).post(channels::save))
        .route("/api/v1/channels/capabilities", get(channels::capabilities))
        .route(v1::channels::DIRECTORY, get(channels::directory))
        .route(v1::channels::BUILD, post(channels::build)
            .layer(axum::extract::DefaultBodyLimit::max(48 * 1024)))
        .route(v1::channels::STANDARD_DESKTOP_CAPABILITIES, get(channels::standard_desktop_capabilities))
        .route(v1::channels::HOME_SUMMARIES, post(channels::home_summaries))
        .route("/api/v1/channels/preview", post(channels::preview))
        .route(ferrex_core::api::types::channels::programme::PROGRAMME_PATH, post(channels::programme))
        .route(v1::channels::COLLECTION_PREVIEW, post(channels::collection_preview))
        .route(v1::channels::PERSONAL_PREVIEW, post(channels::personal_preview))
        .route(v1::channels::FOLLOW, post(channels::follow))
        .route(v1::channels::FOLLOWING, get(channels::following))
        .route(v1::channels::FORECAST, get(channels::forecast))
        .route(v1::channels::INDEPENDENT_SELECTIONS, get(channels::independent_selections))
        .route(v1::channels::SELECTION_PREVIEW, post(channels::selection_preview))
        .route(v1::channels::ACTIVITY, get(channels::activity))
        .route("/api/v1/channels/{id}", get(channels::get).put(channels::update))
        .route("/api/v1/channels/{id}/archive", post(channels::archive))
        .route("/api/v1/channels/{id}/session", get(channels::session))
        .route("/api/v1/channel-mode", get(channels::mode))
        .route("/api/v1/channel-mode/commands", post(channels::command))
        .route("/api/v1/collections/{collection_id}/live",get(live_collections::get_live))
        .route("/api/v1/collections/{collection_id}/live/policy",put(live_collections::accept_policy))
        .route("/api/v1/collections/{collection_id}/live/overlays",post(live_collections::overlay))
        .route("/api/v1/collections/{collection_id}/live/history",get(live_collections::history))
        .route("/api/v1/collections/{collection_id}/live/refresh",post(live_collections::refresh))
        .route("/api/v1/collections/{collection_id}/live/refresh/{request}",get(live_collections::job))
        // Collection endpoints
        .route(v1::collections::ORDERED_DIRECTORY, get(crate::handlers::collection_authoring::ordered_directory))
        .route(v1::collections::ORDERED, get(crate::handlers::collection_authoring::ordered).post(crate::handlers::collection_authoring::edit_ordered)
            // A complete queue can contain up to 32,768 library-qualified selectors.
            .layer(axum::extract::DefaultBodyLimit::max(8 * 1024 * 1024)))
        .route(v1::collections::AUTHORING_EDITS, post(crate::handlers::collection_authoring::edits))
        .route(v1::collections::AUTHORING_MEMBERS, get(crate::handlers::collection_authoring::members))
        .route(v1::collections::AUTHORING_CAPABILITIES, get(crate::handlers::collection_authoring::capabilities))
        .route(v1::collections::BROWSE_PREVIEW, post(crate::handlers::collection_authoring::preview))
        .route(v1::collections::BROWSE_CREATE, post(crate::handlers::collection_authoring::create))
        .route(v1::collections::BROWSE_UPDATE, put(crate::handlers::collection_authoring::update))
        .route(v1::collections::AUTHORING, get(crate::handlers::collection_authoring::read))
        .route(v1::collections::AUTHORING_OPERATION, get(crate::handlers::collection_authoring::operation))
        .route(v1::collections::AUTHORING_OUTCOME, get(crate::handlers::collection_authoring::outcome))
        .route(v1::collections::AUTHORING_RESOLVE, post(crate::handlers::collection_authoring::resolve))
        .route(
            v1::collections::COLLECTION,
            get(collections::list_collections_handler)
                .post(collection_media_handlers::create_collection_handler),
        )
        .route(
            v1::collections::MANUAL_CREATE_ONCE,
            post(collection_media_handlers::create_manual_collection_once_handler),
        )
        .route(
            v1::collections::ITEM,
            get(collections::get_collection_detail_handler)
                .put(collection_media_handlers::update_collection_handler)
                .delete(collection_media_handlers::delete_collection_handler),
        )
        .route(
            v1::collections::ARCHIVE,
            post(collection_media_handlers::archive_collection_handler),
        )
        .route(
            v1::collections::ITEMS,
            get(collections::list_collection_items_handler),
        )
        .route(
            v1::collections::MANUAL_ADD_ITEMS,
            post(collection_media_handlers::manual_add_collection_items_handler),
        )
        .route(
            v1::collections::MANUAL_REMOVE_ITEMS,
            post(collection_media_handlers::manual_remove_collection_items_handler),
        )
        .route(
            v1::collections::MANUAL_REORDER_ITEMS,
            post(collection_media_handlers::manual_reorder_collection_items_handler),
        )
        .route(
            v1::collections::RULE_VALIDATE,
            post(collection_media_handlers::validate_collection_rule_handler),
        )
        .route(
            v1::collections::RULE_PREVIEW,
            post(collection_media_handlers::preview_collection_rule_handler),
        )
        .route(
            v1::collections::RULE_REFRESH,
            post(collection_media_handlers::refresh_collection_rule_handler),
        )
        .route(
            v1::collections::tmdb::IMPORT,
            post(collection_media_handlers::tmdb_import_collection_handler),
        )
        .route(
            v1::collections::tmdb::LIST,
            get(collection_media_handlers::tmdb_list_collections_handler),
        )
        .route(
            v1::shelves::PLACEMENTS,
            get(collections::list_shelf_placements_handler),
        )
        .route(
            v1::shelves::PIN_PLACEMENT,
            post(collection_media_handlers::pin_shelf_placement_handler),
        )
        .route(
            v1::shelves::REORDER_PLACEMENTS,
            post(collection_media_handlers::reorder_shelf_placements_handler),
        )
        // Watch status endpoints
        //
        .route(
            v1::watch::GLOBAL_QUERY,
            post(watch_status_handlers::watch_global_query_handler),
        )
        .route(v1::watch::BULK, post(watch_status_handlers::bulk_watch_handler))
        .route(v1::watch::BULK_PREVIEW, post(watch_status_handlers::bulk_watch_preview_handler))
        .route(
            v1::watch::COMMANDS,
            post(watch_status_handlers::watch_command_handler),
        )
        .route(
            v1::watch::VIEWINGS,
            post(watch_status_handlers::ordinary_viewing_begin_handler),
        )
        .route(
            v1::watch::VIEWING_RENEW,
            post(watch_status_handlers::ordinary_viewing_renew_handler),
        )
        .route(
            v1::watch::VIEWING_OBSERVATIONS,
            post(watch_status_handlers::ordinary_viewing_observation_handler),
        )
        .route(
            v1::watch::UPDATE_PROGRESS,
            post(watch_status_handlers::update_progress_handler),
        )
        .route(
            v1::watch::STATE,
            get(watch_status_handlers::get_watch_state_handler),
        )
        .route(
            v1::watch::CONTINUE,
            get(watch_status_handlers::get_continue_watching_handler),
        )
        .route(
            v1::watch::CLEAR_PROGRESS,
            axum::routing::delete(
                watch_status_handlers::clear_progress_handler,
            ),
        )
        .route(
            v1::watch::MOVIE_WATCHED,
            post(watch_status_handlers::mark_movie_watched_handler)
                .delete(watch_status_handlers::mark_movie_unwatched_handler),
        )
        .route(
            v1::watch::EPISODE_WATCHED,
            post(watch_status_handlers::mark_episode_watched_handler)
                .delete(watch_status_handlers::mark_episode_unwatched_handler),
        )
        .route(
            v1::watch::SERIES_WATCHED,
            post(watch_status_handlers::mark_series_watched_handler)
                .delete(watch_status_handlers::mark_series_unwatched_handler),
        )
        // TV identity-based watch helpers
        .route(
            v1::watch::SERIES_STATE,
            get(watch_status_handlers::get_series_watch_state_handler),
        )
        .route(
            v1::watch::SEASON_STATE,
            get(watch_status_handlers::get_season_watch_state_handler),
        )
        .route(
            v1::watch::SERIES_NEXT,
            get(watch_status_handlers::get_series_next_episode_handler),
        )
        // Media endpoints
        //
        .route(
            v1::media::item::PROGRESS,
            get(watch_status_handlers::get_media_progress_handler),
        )
        .route(
            v1::media::item::COMPLETE,
            post(watch_status_handlers::mark_completed_handler),
        )
        .route(
            v1::media::item::IS_COMPLETED,
            get(watch_status_handlers::is_completed_handler),
        )
        .route(v1::media::item::TRAILERS, get(trailers::of_title))
        .route(v1::media::item::FROM, get(plays_from::of_title))
        // Folder inventory monitoring and control
        .route(v1::folders::INVENTORY, get(get_folder_inventory))
        .route(v1::folders::PROGRESS, get(get_scan_progress))
        //.route(
        //    "/folders/rescan/{folder_id}",
        //    post(trigger_folder_rescan),
        //)
        // Intelligence query APIs
        .route(
            v1::intelligence::LIBRARY_OVERVIEW,
            post(intelligence_handlers::library_overview_handler),
        )
        .route(
            v1::intelligence::FACETS,
            post(intelligence_handlers::facets_handler),
        )
        .route(
            v1::intelligence::CANDIDATE_SEARCH,
            post(intelligence_handlers::candidate_search_handler),
        )
        .route(
            v1::intelligence::TIMED_TEXT_SEARCH,
            post(intelligence_handlers::timed_text_search_handler),
        )
        .route(
            v1::intelligence::ARTIFACT_LIST,
            post(intelligence_handlers::artifact_search_handler),
        )
        .route(
            v1::intelligence::ARTIFACT_SEARCH,
            post(intelligence_handlers::artifact_search_handler),
        )
        .route(
            v1::intelligence::ARTIFACT_DETAIL,
            get(intelligence_handlers::artifact_detail_handler),
        )
        .route(
            v1::intelligence::ITEM_CONTEXT,
            post(intelligence_handlers::item_context_handler),
        )
        .route(
            v1::intelligence::RELATED_CONTEXT,
            post(intelligence_handlers::related_context_handler),
        )
        .route(
            v1::intelligence::RUN_START,
            post(intelligence_handlers::run_start_handler),
        )
        .route(
            v1::intelligence::RUN_STATUS,
            get(intelligence_handlers::run_status_handler)
                .post(intelligence_handlers::run_cancel_handler),
        )
        .route(
            v1::intelligence::RUN_EVENTS,
            get(intelligence_handlers::run_events_sse_handler),
        )
        .route(
            v1::intelligence::RUN_AUDIT,
            post(intelligence_handlers::run_audit_handler),
        )
        .route(
            v1::intelligence::DRAFT_ARTIFACT_LIST,
            get(intelligence_handlers::draft_artifact_list_handler),
        )
        .route(
            v1::intelligence::DRAFT_ARTIFACT_DETAIL,
            get(intelligence_handlers::draft_artifact_detail_handler),
        )
        .route(
            v1::intelligence::PROVIDER_STATUS,
            get(intelligence_handlers::provider_status_handler),
        )
        .merge(crate::handlers::home::routes(std::sync::Arc::new(ferrex_core::domain::home::HomeCatalog::production())))
        // Account-scoped portable history; shares the authenticated corpus layer.
        .route(v1::artwork::ENTITY, get(crate::handlers::artwork::get).put(crate::handlers::artwork::put))
        .route(v1::artwork::UPLOAD, post(crate::handlers::artwork::upload).delete(crate::handlers::artwork::cancel).layer(axum::extract::DefaultBodyLimit::max(ferrex_core::api::types::artwork::ARTWORK_MAX_UPLOAD_BYTES)))
        .route(v1::native::CAPABILITIES, get(crate::handlers::native_capabilities::get))
        .route(v1::native::HISTORY, get(crate::handlers::history::list))
        .route(v1::native::HISTORY_ITEM, get(crate::handlers::history::reopen).put(crate::handlers::history::put).delete(crate::handlers::history::delete))
        .route(v1::native::HISTORY_CLEAR, post(crate::handlers::history::clear))
        .route(v1::native::HISTORY_IMPORT, post(crate::handlers::history::import).layer(axum::extract::DefaultBodyLimit::max(1024 * 1024)))
        // Query system
        .route(v1::media::QUERY, post(query_media_handler))
        .route(v1::media::SEARCH, post(global_search_handler))
        .route(v1::discovery::CONNECTIONS, post(media_connections::explore))
        .route(v1::discovery::INTERESTS, post(media_connections::interest))
        .route(v1::discovery::RUNS, post(semantic_discovery::start))
        .route(v1::discovery::REFINEMENTS, post(semantic_discovery::refine))
        .route(v1::discovery::COMPARISONS, post(semantic_discovery::compare))
        .route(v1::discovery::PROFILES, get(semantic_discovery::profiles))
        .route(v1::discovery::PIPELINE_CAPABILITIES, get(semantic_discovery::pipeline_capabilities))
        .route(v1::discovery::CONSIDERED, get(semantic_discovery::considered))
        .route(v1::discovery::CONSIDERED_IDENTITIES, post(semantic_discovery::considered_identities))
        .route(v1::discovery::REQUEST, get(semantic_discovery::operation))
        .route(v1::collections::LIVE_CREATE_FROM_PROPOSAL, post(live_collections::create_from_proposal))
        .route(v1::collections::LIVE_CREATION_REQUEST, get(live_collections::creation_operation))
        .route(v1::discovery::PROPOSAL, get(semantic_discovery::read))
        .route(v1::discovery::CANCEL, post(semantic_discovery::cancel))
        // Scanning: pending-based triggers and counts
        //.route(
        //    "/libraries/{id}/scan/pending",
        //    post(crate::media::scan::scan_handlers::scan_pending_for_library_handler),
        //)
        //.route(
        //    "/libraries/scan/pending",
        //    post(crate::media::scan::scan_handlers::scan_pending_for_all_libraries_handler),
        //)
        //.route(
        //    "/libraries/scan/pending-count",
        //    get(crate::media::scan::scan_handlers::pending_count_all_libraries_handler),
        //)
        // Refresh metadata for a specific media item (by marking its folder pending)
        //.route(
        //    "/media/{media_type}/{id}/refresh",
        //    post(crate::media::scan::scan_handlers::efresh_metadata_handler),
        //)
        // Streaming endpoints
        //
        .route(
            v1::stream::REPORT_PROGRESS,
            post(stream_handlers::report_progress_handler),
        )
        .route(
            v1::stream::PLAYBACK_TICKET,
            get(stream_handlers::playback_ticket_handler),
        )
        .route(v1::stream::CUES, get(crate::handlers::stream::playback::cues)
            .post(crate::handlers::stream::playback::report_cue)
            .layer(axum::extract::DefaultBodyLimit::max(1024)))
        .route(v1::stream::PLAYBACK, post(crate::handlers::stream::playback::open).layer(axum::extract::DefaultBodyLimit::max(64 * 1024)))
        .route(v1::stream::PLAYBACK_ITEM, axum::routing::delete(crate::handlers::stream::playback::close))
        // Sync session endpoints
        // Unimplemented
        //.route(
        //    "/sync/sessions",
        //    post(sync_handlers::create_sync_session_handler),
        //)
        //.route(
        //    "/sync/sessions/join/{code}",
        //    get(sync_handlers::join_sync_session_handler),
        //)
        //.route(
        //    "/sync/sessions/{id}",
        //    axum::routing::delete(sync_handlers::leave_sync_session_handler),
        //)
        //.route(
        //    "/sync/sessions/{id}/state",
        //    get(sync_handlers::get_sync_session_state_handler),
        //)
        .route(v1::sync::WEBSOCKET, axum::routing::any(websocket_handler))
        .merge(discovery_diagnostic_routes())
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            auth::middleware::auth_middleware,
        ))
}

/// Create libraries routes
fn create_libraries_routes(state: AppState) -> Router<AppState> {
    let orders = middleware::from_fn(to_the_end);
    Router::new()
        //.route("/library/events/sse", get(media_events_sse_handler))
        .route(
            v1::libraries::COLLECTION,
            get(get_libraries_with_media_handler)
                .post(create_library_handler)
                .layer(orders.clone()),
        )
        .route(
            v1::libraries::ITEM,
            get(get_library_handler)
                .put(update_library_handler)
                .delete(delete_library_handler)
                .layer(orders.clone()),
        )
        .route(
            v1::libraries::RESET,
            post(reset_library_handler).layer(orders),
        )
        .route(
            v1::libraries::DISCOVERY,
            get(discovery::get_library_discovery_handler),
        )
        .route(v1::libraries::MEDIA, get(get_library_media_handler))
        .route(
            v1::libraries::movie_batches::COLLECTION,
            get(get_movie_reference_batch_bundle_handler),
        )
        .route(
            v1::libraries::movie_batches::ITEM,
            get(get_movie_reference_batch_handler),
        )
        .route(
            v1::libraries::movie_batches::SYNC,
            post(post_movie_reference_batch_sync_handler),
        )
        .route(
            v1::libraries::movie_batches::FETCH,
            post(post_movie_reference_batch_fetch_handler),
        )
        .route(
            v1::libraries::series_bundles::COLLECTION,
            get(get_series_bundle_bundle_handler),
        )
        .route(
            v1::libraries::series_bundles::ITEM,
            get(get_series_bundle_handler),
        )
        .route(
            v1::libraries::series_bundles::SYNC,
            post(post_series_bundle_sync_handler),
        )
        .route(
            v1::libraries::series_bundles::FETCH,
            post(post_series_bundle_fetch_handler),
        )
        .route(
            v1::libraries::INDEX_CAPABILITIES,
            get(crate::handlers::media::catalog_indices::capabilities_handler),
        )
        .route(
            v1::libraries::ALL_INDICES,
            post(crate::handlers::media::catalog_indices::all_handler),
        )
        .route(
            v1::media::RESOLVE_REFERENCES,
            post(crate::handlers::media::catalog_indices::resolve_handler),
        )
        .route(
            v1::media::RESOLVE_CARDS,
            post(crate::handlers::media::cards::resolve_handler),
        )
        .route(
            v1::libraries::SORTED_INDICES,
            get(get_library_sorted_indices_handler),
        )
        .route(
            v1::libraries::FILTERED_INDICES,
            post(post_library_filtered_indices_handler),
        )
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            auth::middleware::auth_middleware,
        ))
}

fn create_scan_routes(state: AppState) -> Router<AppState> {
    Router::new()
        .route(v1::libraries::scans::START, post(start_scan_handler))
        .route(
            v1::libraries::scans::RECOVERY_CAPABILITIES,
            get(crate::handlers::scan::recovery::capabilities),
        )
        .route(
            v1::libraries::scans::ACTIVE,
            get(crate::handlers::scan::recovery::active_runs),
        )
        .route(
            v1::libraries::scans::RUN_STATUS,
            get(crate::handlers::scan::recovery::run_status),
        )
        .route(
            v1::libraries::scans::START_COMMAND,
            get(crate::handlers::scan::recovery::start_command),
        )
        .route(v1::libraries::scans::PAUSE, post(pause_scan_handler))
        .route(v1::libraries::scans::RESUME, post(resume_scan_handler))
        .route(v1::libraries::scans::CANCEL, post(cancel_scan_handler))
        .route(v1::scan::ACTIVE, get(active_scans_handler))
        .route(v1::scan::HISTORY, get(scan_history_handler))
        .route(
            v1::admin::MEDIA_PROBLEMS,
            get(crate::handlers::scan::problems::list),
        )
        .route(v1::scan::PROGRESS, get(latest_progress_handler))
        .route(v1::scan::EVENTS, get(scan_events_handler))
        .route(v1::scan::PROGRESS_STREAM, get(scan_progress_sse_handler))
        .route(v1::scan::METRICS, get(scan_metrics_handler))
        .route(v1::scan::CONFIG, get(scan_config_handler))
        .route(v1::transcripts::REFRESH, post(refresh_transcript_handler))
        .route(v1::transcripts::PURGE, post(purge_transcript_handler))
        .route(v1::transcripts::REBUILD, post(rebuild_transcript_handler))
        .route(v1::events::MEDIA, get(media_events_sse_handler))
        .route_layer(middleware::from_fn(to_the_end))
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            auth::middleware::auth_middleware,
        ))
}

fn create_image_routes(state: AppState) -> Router<AppState> {
    Router::new()
        .route(v1::images::MANIFEST, post(post_image_manifest_handler))
        .route(v1::images::IID_ITEM, get(get_image_iid_handler))
        .route(v1::images::BLOB_ITEM, get(get_image_blob_handler))
        .route(v1::images::EVENTS, get(image_events_sse_handler))
        // Image handlers read only the session, user and AuthorizedCorpus;
        // skipping the per-request RBAC load is the only difference.
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            auth::middleware::content_auth_middleware,
        ))
}

/// Create the administrative routes, for those who have the permission
fn create_admin_routes(state: AppState) -> Router<AppState> {
    admin_routes()
        // route_layer applies inside-out, so that nothing begins before both
        // guards have agreed.
        .route_layer(middleware::from_fn(to_the_end))
        .route_layer(middleware::from_fn(auth::middleware::admin_middleware))
        .route_layer(middleware::from_fn_with_state(
            state,
            auth::middleware::auth_middleware,
        ))
}

/// `ferrex_console::access` says which permission each of them needs; add new
/// ones there too.
pub(crate) fn admin_routes() -> Router<AppState> {
    let router = Router::new()
        .route(
            ferrex_console::broadcast::ACTIVATE,
            post(crate::infra::broadcast::admin::activate)
                .layer(axum::extract::DefaultBodyLimit::max(1024)),
        )
        .route(
            ferrex_console::broadcast::LOOKUP,
            post(crate::infra::broadcast::admin::lookup)
                .layer(axum::extract::DefaultBodyLimit::max(4096)),
        )
        .route(
            ferrex_console::broadcast::SETUP,
            get(crate::infra::broadcast::admin::read)
                .put(crate::infra::broadcast::admin::save)
                .layer(axum::extract::DefaultBodyLimit::max(96 * 1024)),
        )
        .route(
            v1::discovery::BUDGET,
            get(semantic_discovery::budget)
                .put(semantic_discovery::update_budget),
        )
        .route(
            v1::admin::USER_CONTENT_ACCESS,
            get(crate::handlers::users::content_access::get_policy)
                .put(crate::handlers::users::content_access::update_policy),
        )
        .route(v1::admin::USERS, get(admin_handlers::list_all_users))
        .route(
            v1::admin::USERS,
            post(admin_user_management::admin_create_user),
        )
        .route(
            v1::admin::USER_ROLES,
            put(admin_handlers::assign_user_roles),
        )
        .route(
            v1::admin::USER_ITEM,
            put(admin_user_management::admin_update_user),
        )
        .route(
            v1::admin::USER_ITEM,
            axum::routing::delete(admin_user_management::admin_delete_user),
        )
        .route(
            v1::admin::USER_SESSIONS,
            get(admin_handlers::get_user_sessions_admin),
        )
        .route(
            v1::admin::REVOKE_SESSION,
            axum::routing::delete(admin_handlers::revoke_user_session_admin),
        )
        .route(v1::admin::STATS, get(admin_handlers::get_admin_stats))
        .route(
            v1::admin::CHANGES,
            get(crate::handlers::admin::changes::list),
        )
        .route(MEDIA_ROOT_BROWSER, get(media_root::browse_media_root))
        .route(
            v1::admin::playback::ACTIVITY,
            get(crate::handlers::admin::playback::activity),
        )
        .route(
            v1::admin::playback::LIMITS,
            put(crate::handlers::admin::playback::limit),
        )
        .route(
            v1::admin::playback::TEST,
            post(crate::handlers::admin::playback::test),
        )
        .route(
            v1::admin::playback::STOP,
            post(crate::handlers::admin::playback::stop),
        )
        .route(
            v1::admin::playback::DEVICES,
            get(crate::handlers::admin::playback::devices),
        )
        .route(
            v1::admin::playback::COVERAGE,
            get(crate::handlers::admin::playback::coverage),
        )
        // Admin session management for PIN authentication
        .route(
            v1::admin::sessions::REGISTER,
            post(admin_handlers::register_admin_session),
        )
        .route(
            v1::admin::sessions::REMOVE,
            axum::routing::delete(admin_handlers::remove_admin_session),
        )
        .route(
            v1::discovery::MODEL,
            get(crate::handlers::discovery_settings::get_model_settings)
                .put(crate::handlers::discovery_settings::update_model_settings)
                .layer(axum::extract::DefaultBodyLimit::max(4 * 1024)),
        )
        .route(
            wire::SETTINGS,
            get(admin_settings::read).put(admin_settings::change),
        )
        .route(health::HEALTH, get(admin_health::read))
        .route(health::LOOK_AGAIN, post(admin_health::look))
        .route(machine::MACHINE, get(admin_machine::read))
        .route(log::LOG, get(admin_log::read))
        .route(log::REPORT, get(admin_log::report))
        .route(
            people::PEOPLE,
            get(admin_people::everybody).post(admin_people::add),
        )
        .route(
            people::PERSON,
            put(admin_people::change).delete(admin_people::remove),
        )
        .route(people::SIGN_OUT, post(admin_people::sign_out))
        .route(
            people::DEVICE,
            axum::routing::delete(admin_people::remove_device),
        )
        .route(
            libraries::LIBRARIES,
            get(admin_libraries::read).post(admin_libraries::add),
        )
        .route(
            libraries::LIBRARY,
            put(admin_libraries::change).delete(admin_libraries::remove),
        )
        .route(libraries::SCAN, post(admin_libraries::scan))
        .route(libraries::RESET, post(admin_libraries::reset))
        .route(libraries::FOLDERS, get(admin_libraries::folders))
        .route(
            v1::admin::playback_markers::LIBRARY,
            get(admin_markers::library)
                .post(admin_markers::maintain)
                .layer(axum::extract::DefaultBodyLimit::max(4 * 1024)),
        )
        .route(
            v1::admin::playback_markers::STATUS,
            get(admin_markers::status),
        )
        .route(
            v1::admin::playback_markers::FILE,
            get(admin_markers::file)
                .post(admin_markers::edit)
                .layer(axum::extract::DefaultBodyLimit::max(32 * 1024)),
        )
        .route(
            v1::admin::playback_markers::EDGE,
            post(admin_markers::edge)
                .layer(axum::extract::DefaultBodyLimit::max(1024)),
        )
        .route(review::REVIEW, get(admin_review::read))
        .route(review::DECIDE, post(admin_review::decide))
        .route(review::local::PATH, post(admin_review::local))
        .route(review::music::PATH, post(admin_review::music))
        .route(
            review::music::REFERENCE,
            post(admin_review::music_reference)
                .layer(axum::extract::DefaultBodyLimit::max(256)),
        )
        .route(review::progress::PATH, post(admin_review::progress::handle))
        .route(review::CASE, get(admin_review::case))
        .route(review::SHOKO, post(admin_review::compare_shoko))
        .route(review::SEARCH, get(admin_review::search))
        .route(review::EFFECT, get(admin_review::effect))
        .route(review::ART, get(admin_review::picture))
        .route(viewing::HISTORY, get(admin_viewing::history))
        .route(viewing::STATISTICS, get(admin_viewing::statistics))
        .route(day::DAY, get(admin_jobs::last_day))
        .route(jobs::JOBS, get(admin_jobs::read))
        .route(jobs::TRY_AGAIN, post(admin_jobs::try_again))
        .route(jobs::FORGET, post(admin_jobs::forget))
        .route(jobs::RUN, post(admin_jobs::run))
        .route(
            backup::BACKUPS,
            get(admin_backup::read).post(admin_backup::make),
        )
        .route(
            backup::UPLOAD,
            post(admin_backup::upload)
                .layer(axum::extract::DefaultBodyLimit::disable()),
        )
        .route(
            backup::BACKUP,
            get(admin_backup::download).delete(admin_backup::remove),
        )
        .route(backup::RESTORE, post(admin_backup::restore))
        .route(backup::GO_ON, post(admin_backup::go_on))
        .route(
            backup::START_FROM_NOTHING,
            post(admin_backup::start_from_nothing),
        )
        .route(connections::CONNECTIONS, get(admin_connections::read))
        .route(connections::KEYS, post(admin_connections::make_key))
        .route(
            connections::KEY,
            axum::routing::delete(admin_connections::revoke_key),
        )
        .route(connections::TARGETS, post(admin_connections::add_target))
        .route(
            connections::TARGET,
            put(admin_connections::change_target)
                .delete(admin_connections::remove_target),
        )
        .route(connections::TRY_TARGET, post(admin_connections::try_target))
        .route(connections::PROGRAMS, post(admin_connections::connect))
        .route(
            connections::PROGRAM,
            put(admin_connections::change_program)
                .delete(admin_connections::disconnect),
        )
        .route(connections::VISIT, post(admin_connections::visit))
        .route(
            connections::TRY_PROGRAM,
            post(admin_connections::try_program),
        )
        .route(
            origins::ORIGINS,
            get(admin_origins::read).post(admin_origins::connect),
        )
        .route(origins::TRY, post(admin_origins::try_out))
        .route(shares::ACCEPT, post(admin_shares::accept))
        .route(
            shares::SHARES,
            get(admin_shares::read).post(admin_shares::invite),
        )
        .route(
            shares::SHARE,
            put(admin_shares::change).delete(admin_shares::end),
        )
        .route(shares::AGREE, post(admin_shares::agree))
        .route(shares::PAUSE, put(admin_shares::pause))
        .route(shares::USE, get(admin_shares::usage))
        .route(shares::TITLES, get(admin_shares::titles))
        .route(shares::COLLECTIONS, get(admin_shares::collections))
        .route(shares::CHOICES, get(admin_shares::choices))
        .route(shares::PREVIEW, post(admin_shares::preview))
        .route(
            shares::VIEWER,
            axum::routing::delete(admin_shares::forget_viewer),
        )
        .route(
            origins::ORIGIN,
            put(admin_origins::change).delete(admin_origins::disconnect),
        )
        .route(origins::SWITCH, put(admin_origins::switch))
        .route(origins::AUDIENCE, put(admin_origins::keep_to))
        .route(
            origins::REFRESH,
            post(admin_origins::refresh).delete(admin_origins::stop_refresh),
        )
        .route(origins::OVERVIEW, get(admin_catalogue::overview))
        .route(origins::SECTIONS, get(admin_catalogue::sections))
        .route(origins::LANGUAGES, get(admin_catalogue::languages))
        .route(
            origins::OFFERS,
            get(admin_catalogue::page).put(admin_catalogue::decide_many),
        )
        .route(origins::NUMBERS, get(admin_catalogue::numbers))
        .route(
            origins::OFFER,
            get(admin_catalogue::about).put(admin_catalogue::decide),
        )
        .route(origins::COVER, get(admin_catalogue::poster))
        .route(origins::COMPARE, get(admin_catalogue::compare))
        .route(origins::TITLES, get(admin_catalogue::titles))
        .route(origins::UNCLEAR, get(admin_catalogue::unclear))
        .route(
            origins::RULES,
            get(admin_catalogue::read_rules).put(admin_catalogue::put_rules),
        )
        .route(origins::PREVIEW, post(admin_catalogue::preview))
        .route(
            origins::PREVIEW_TITLES,
            post(admin_catalogue::preview_titles),
        )
        .route(wire::CHECK, post(admin_settings::check))
        .route(wire::HISTORY, get(admin_settings::history))
        .route(wire::UNDO, post(admin_settings::undo))
        .route(
            v1::admin::security::SETTINGS,
            get(security_settings_handlers::get_security_settings)
                .put(security_settings_handlers::update_security_settings),
        )
        .route(
            v1::admin::dev::RESET_CHECK,
            get(dev_handlers::check_reset_status),
        )
        .route(
            v1::admin::dev::RESET_DATABASE,
            post(dev_handlers::reset_database),
        );

    #[cfg(feature = "demo")]
    let router = router
        .route(v1::admin::demo::STATUS, get(demo_handlers::status))
        .route(v1::admin::demo::RESET, post(demo_handlers::reset))
        .route(v1::admin::demo::RESIZE, post(demo_handlers::resize));

    router
}

/// Create role management routes
fn create_role_routes(state: AppState) -> Router<AppState> {
    Router::new()
        .route(v1::roles::LIST, get(role_handlers::list_roles_handler))
        .route(
            v1::roles::PERMISSIONS,
            get(role_handlers::list_permissions_handler),
        )
        .route(
            v1::roles::USER_PERMISSIONS,
            get(role_handlers::get_user_permissions_handler),
        )
        .route(
            v1::roles::USER_ROLES,
            put(role_handlers::assign_user_roles_handler),
        )
        .route(
            v1::roles::OVERRIDE_PERMISSION,
            post(role_handlers::override_user_permission_handler),
        )
        .route(
            v1::roles::MY_PERMISSIONS,
            get(role_handlers::get_my_permissions_handler),
        )
        .route_layer(middleware::from_fn_with_state(
            state.clone(),
            auth::middleware::auth_middleware,
        ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn library_reset_route_is_valid_axum_syntax() {
        let _: Router<AppState> = Router::new()
            .route(v1::libraries::RESET, post(reset_library_handler));
    }
}

fn discovery_diagnostic_routes() -> Router<AppState> {
    #[cfg(feature = "discovery-diagnostics")]
    {
        Router::new().route(
            v1::discovery::EVALUATED_EVIDENCE,
            get(semantic_discovery::evaluated_evidence),
        )
    }
    #[cfg(not(feature = "discovery-diagnostics"))]
    {
        Router::new()
    }
}
