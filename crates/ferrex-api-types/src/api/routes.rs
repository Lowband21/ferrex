macro_rules! v1_path {
    ($path:literal) => {
        concat!("/api/v1", $path)
    };
}

/// Versioned API route definitions shared across Ferrex services
pub mod v1 {
    pub mod story {
        pub const SOURCE: &str = v1_path!("/story/source/{file_id}");
        pub const SETTINGS: &str = v1_path!("/story/settings");
        pub const COVERAGE: &str = v1_path!("/story/coverage");
        pub const CONTEXT: &str = v1_path!("/story/context");
        pub const EXCHANGE: &str = v1_path!("/story/exchange");
        pub const PLACES: &str = v1_path!("/story/places");
        pub const STILL: &str = v1_path!("/story/still");
        pub const RECOVER: &str = v1_path!("/story/recover");
        pub const ANCHOR: &str = v1_path!("/story/anchor");
        pub const READ_ANCHOR: &str = v1_path!("/story/anchor/{file_id}");
        pub const PREVIEW: &str = v1_path!("/story/preview");
        pub const THREADS: &str = v1_path!("/story/threads");
        pub const REEL: &str = v1_path!("/story/reels/{id}");
        pub const TOGETHER: &str = v1_path!("/story/together");
        pub const DRAFT: &str = v1_path!("/story/edits/draft");
        pub const INSPECT: &str = v1_path!("/story/edits/inspect");
        pub const ALIGN: &str = v1_path!("/story/edits/align");
        pub const EDITS: &str = v1_path!("/story/edits");
        pub const EDIT: &str = v1_path!("/story/edits/{id}");
        pub const SCENES: &str = v1_path!("/story/edits/{id}/scenes");
        pub const FROM_REPLAY: &str = v1_path!("/story/edits/from-replay/{id}");
        pub const WINDOW: &str = v1_path!("/story/edits/{id}/window");
        pub const CHECKPOINT: &str = v1_path!("/story/edits/{id}/checkpoint");
    }

    /// One coordinated catalog schema shared by every host.
    pub mod catalog {
        pub const LIBRARIES: &str = v1_path!("/catalog/libraries");
        pub const MANAGE: &str = v1_path!("/catalog/manage");
        pub const MUSIC_COVERS: &str = v1_path!("/catalog/music-covers");
        pub const DISCOVERY: &str = v1_path!("/catalog/discovery");
        pub const PLAY_QUEUE: &str = v1_path!("/catalog/play-queue");
        pub const WORKING_ORDER: &str = v1_path!("/catalog/working-order");
        pub const PLAYLISTS: &str = v1_path!("/catalog/playlists");
        pub const PERSONAL_OPEN: &str = v1_path!("/catalog/playlists/personal");
        pub const PLAYLIST_OPEN: &str = v1_path!("/catalog/playlists/open");
        pub const LISTENING_TRANSFER: &str =
            v1_path!("/catalog/listening-transfer");
        pub const PROFILE_OPEN: &str =
            v1_path!("/catalog/offline/profile/open");
        pub const PROFILE_PERMIT: &str =
            v1_path!("/catalog/offline/profile/permit");
        pub const PROFILE_EVENT: &str =
            v1_path!("/catalog/offline/profile/event");
        pub const PROFILE_FILE: &str = v1_path!(
            "/catalog/{library}/{item}/{edition}/{rendition}/{part}/{manifest_revision}/{asset_revision}/offline"
        );
        pub const OFFLINE: &str = v1_path!("/catalog/offline");
        pub const OFFLINE_EVENT: &str = v1_path!("/catalog/offline/event");
        pub const ROOM: &str = v1_path!("/catalog/room");
        pub const VIDEO_WATCH: &str = v1_path!("/catalog/video-watch");
        pub const VIEWER: &str = v1_path!("/catalog/viewer");
        pub const MEMBERSHIP: &str = v1_path!("/catalog/membership");
        pub const SCAN: &str = v1_path!("/catalog/libraries/{library}/scan");
        pub const PAGE: &str = v1_path!("/catalog/page");
        pub const GRID: &str = v1_path!("/catalog/grid");
        pub const CHANGES: &str = v1_path!("/catalog/changes");
        pub const CHILDREN: &str = v1_path!("/catalog/children");
        pub const DETAIL: &str = v1_path!("/catalog/detail");
        pub const COLLECTION_VIDEO: &str =
            v1_path!("/catalog/collection-video");
        pub const VIDEO_SELECTION: &str = v1_path!("/catalog/video-selection");
        pub const OPEN: &str = v1_path!("/catalog/open");
        pub const POSITION: &str = v1_path!("/catalog/position");
        pub const ARTWORK: &str =
            v1_path!("/catalog/{library}/{item}/artwork/{slot}/{revision}");
        pub const LISTEN: &str = v1_path!(
            "/catalog/{library}/{item}/{edition}/{rendition}/{part}/{manifest_revision}/{asset_revision}/audio/{kbps}"
        );
        pub const RESOURCE: &str = v1_path!(
            "/catalog/{library}/{item}/{edition}/{rendition}/{part}/{manifest_revision}/{asset_revision}"
        );
    }

    pub mod artwork {
        pub const ENTITY: &str = v1_path!("/artwork/{kind}/{id}");
        pub const UPLOAD: &str = v1_path!("/artwork/uploads/{id}");
    }
    pub mod channels {
        pub const BUILD: &str = v1_path!("/channels/build");
        pub const DIRECTORY: &str = v1_path!("/channels/directory");
        pub const COLLECTION_PREVIEW: &str =
            "/api/v1/channels/collection-preview";
        pub const PERSONAL_PREVIEW: &str =
            v1_path!("/channels/personal-preview");
        pub const FORECAST: &str = v1_path!("/channels/{id}/forecast");
        pub const INDEPENDENT_SELECTIONS: &str =
            v1_path!("/channels/{id}/independent-selections");
        pub const SELECTION_PREVIEW: &str =
            v1_path!("/channels/selection-preview");
        pub const ACTIVITY: &str = v1_path!("/channels/{id}/activity");
        pub const STANDARD_DESKTOP_CAPABILITIES: &str =
            v1_path!("/channels/standard-desktop/capabilities");
        pub const HOME_SUMMARIES: &str = v1_path!("/channels/home-summaries");
        pub const FOLLOW: &str = v1_path!("/channels/follow");
        pub const FOLLOWING: &str = v1_path!("/channels/following");
    }
    pub mod home {
        pub const READ_ROWS: &str = v1_path!("/home/rows:read");
        pub const ALBUM_COLLECTION: &str = v1_path!("/home/album-collection");
        pub const ATTACH: &str = v1_path!("/home/rows:attach");
        pub const DETACH: &str = v1_path!("/home/rows:detach");
        pub const ROOT: &str = v1_path!("/home");
        pub const LAYOUT: &str = v1_path!("/home/layout");
        pub const COPY: &str = v1_path!("/home/rows/{row_key}:copy");
    }
    pub mod native {
        pub const CAPABILITIES: &str = v1_path!("/native-capabilities");
        pub const HISTORY: &str = v1_path!("/history");
        pub const HISTORY_ITEM: &str = v1_path!("/history/{entry_id}");
        pub const HISTORY_CLEAR: &str = v1_path!("/history:clear");
        pub const HISTORY_IMPORT: &str = v1_path!("/history:import");
    }

    pub const ROOT: &str = "/api/v1";
    pub const VERSION: &str = "v1";

    pub mod auth {
        pub mod tv {
            pub const CAPABILITIES: &str = "/api/v1/auth/tv/capabilities";
            pub const REQUESTS: &str = "/api/v1/auth/tv/requests";
            pub const REVIEW: &str = "/api/v1/auth/tv/review";
            pub const STATUS: &str = "/api/v1/auth/tv/requests/{id}/status";
            pub const DECISION: &str = "/api/v1/auth/tv/requests/{id}/decision";
            pub const REDEEM: &str = "/api/v1/auth/tv/requests/{id}/redeem";
            pub const CANCEL: &str = "/api/v1/auth/tv/requests/{id}/cancel";
            pub const ABANDON: &str = "/api/v1/auth/tv/requests/{id}/abandon";
        }
        pub const REGISTER: &str = v1_path!("/auth/register");
        pub const LOGIN: &str = v1_path!("/auth/login");
        pub const REFRESH: &str = v1_path!("/auth/refresh");
        pub const LOGOUT: &str = v1_path!("/auth/logout");

        pub mod device {
            pub const ENROLLMENT: &str = v1_path!("/auth/device/enrollment");
            pub const ENROLLMENT_CHALLENGE: &str =
                v1_path!("/auth/device/enrollment/challenge");
            pub const LOGIN: &str = v1_path!("/auth/device/login");
            pub const PIN_LOGIN: &str = v1_path!("/auth/device/pin");
            pub const PIN_CHALLENGE: &str =
                v1_path!("/auth/device/pin/challenge");
            pub const KNOWN_USERS: &str = v1_path!("/auth/device/users");
            pub const STATUS: &str = v1_path!("/auth/device/status");
            pub const SET_PIN: &str = v1_path!("/auth/device/pin/set");
            pub const CHANGE_PIN: &str = v1_path!("/auth/device/pin/change");
            pub const REMOVE_PIN: &str = v1_path!("/auth/device/pin/remove");
            pub const LIST: &str = v1_path!("/auth/device/list");
            pub const REVOKE: &str = v1_path!("/auth/device/revoke");
            pub const REMOVE: &str = v1_path!("/auth/device/remove");
            pub const VALIDATE_TRUST: &str = v1_path!("/auth/device/validate");
            pub const REVOKE_TRUST: &str =
                v1_path!("/auth/device/revoke-trust");
            pub const LIST_TRUSTED: &str = v1_path!("/auth/device/trusted");
            pub const EXTEND_TRUST: &str =
                v1_path!("/auth/device/extend-trust");
        }
    }

    pub mod users {
        pub const COLLECTION: &str = v1_path!("/users");
        pub const LIST_AUTH: &str = v1_path!("/users/list");
        pub const CURRENT: &str = v1_path!("/users/me");
        pub const CURRENT_PREFERENCES: &str = v1_path!("/users/me/preferences");
        /// The colors of all apps of the account, and what is behind the pages.
        pub const LOOK: &str = v1_path!("/users/me/look");
        /// What is behind the pages, as a picture with the name from there.
        pub const LOOK_PICTURE: &str =
            v1_path!("/users/me/look/pictures/{name}");
        pub const CHANGE_PASSWORD: &str = v1_path!("/users/me/password");
        pub const ITEM: &str = v1_path!("/users/{id}");

        #[deprecated(
            note = "User session routes are being migrated to the auth domain"
        )]
        pub mod sessions {
            pub const COLLECTION: &str = v1_path!("/users/sessions");
            pub const ITEM: &str = v1_path!("/users/sessions/{id}");
        }
    }

    pub mod setup {
        pub const STATUS: &str = v1_path!("/setup/status");
        pub const CREATE_ADMIN: &str = v1_path!("/setup/admin");
        pub const CLAIM_START: &str = v1_path!("/setup/claim/start");
        pub const CLAIM_CONFIRM: &str = v1_path!("/setup/claim/confirm");
    }

    pub mod media {
        pub const RESOLVE_CARDS: &str = v1_path!("/media/cards:resolve");
        pub const RESOLVE_REFERENCES: &str =
            v1_path!("/media/references:resolve");
        pub const QUERY: &str = v1_path!("/media/query");
        pub const SEARCH: &str = v1_path!("/search");

        pub mod item {
            pub const PROGRESS: &str = v1_path!("/media/{id}/progress");
            pub const COMPLETE: &str = v1_path!("/media/{id}/complete");
            pub const IS_COMPLETED: &str = v1_path!("/media/{id}/is-completed");
            pub const TRAILERS: &str = v1_path!("/media/{id}/trailers");
            pub const FROM: &str = v1_path!("/media/{id}/from");
        }
    }

    pub mod discovery {
        pub const CONNECTIONS: &str = v1_path!("/discovery/connections");
        pub const INTERESTS: &str = v1_path!("/discovery/interests");
        pub const RUNS: &str = v1_path!("/discovery/runs");
        pub const REFINEMENTS: &str = v1_path!("/discovery/refinements");
        pub const COMPARISONS: &str = v1_path!("/discovery/comparisons");
        pub const PROFILES: &str = v1_path!("/discovery/profiles");
        pub const REQUEST: &str = v1_path!("/discovery/requests/{request_id}");
        pub const PROPOSAL: &str =
            v1_path!("/discovery/proposals/{proposal_id}");
        pub const CONSIDERED: &str =
            v1_path!("/discovery/proposals/{proposal_id}/considered");
        pub const EVALUATED_EVIDENCE: &str =
            v1_path!("/discovery/proposals/{proposal_id}/evaluated-evidence");
        pub const CONSIDERED_IDENTITIES: &str =
            v1_path!("/discovery/proposals/{proposal_id}/considered:lookup");
        pub const PIPELINE_CAPABILITIES: &str =
            v1_path!("/discovery/pipeline-capabilities");
        pub const CANCEL: &str =
            v1_path!("/discovery/proposals/{proposal_id}/cancel");
        pub const BUDGET: &str = v1_path!("/admin/discovery/budget");
        pub const MODEL: &str = v1_path!("/admin/discovery/model");
        pub const EXPLORE: &str = v1_path!("/discovery/explore");
        pub const RESUME: &str = v1_path!("/discovery/resume");
    }

    pub mod sharing {
        pub const USERS: &str = v1_path!("/sharing/users");
        pub const COLLECTION: &str =
            v1_path!("/collections/{collection_id}/visibility");
        pub const CHANNEL: &str = v1_path!("/channels/{id}/visibility");
        pub const PLAYLIST: &str =
            v1_path!("/music/{library}/playlists/{id}/visibility");
    }

    pub mod collections {
        pub const ORDERED_DIRECTORY: &str = v1_path!("/collections/ordered");
        pub const ORDERED: &str =
            v1_path!("/collections/{collection_id}/ordered");
        pub const AUTHORING_EDITS: &str =
            v1_path!("/collections/{collection_id}/edits");
        pub const AUTHORING_MEMBERS: &str =
            v1_path!("/collections/{collection_id}/authoring-members");
        pub const AUTHORING_CAPABILITIES: &str =
            v1_path!("/collections/authoring-capabilities");
        pub const BROWSE_PREVIEW: &str =
            v1_path!("/collections/browse-preview");
        pub const BROWSE_CREATE: &str = v1_path!("/collections/browse");
        pub const BROWSE_UPDATE: &str =
            v1_path!("/collections/{collection_id}/browse");
        pub const AUTHORING: &str =
            v1_path!("/collections/{collection_id}/authoring");
        pub const AUTHORING_OPERATION: &str =
            v1_path!("/collections/authoring-operations/{operation_id}");
        pub const AUTHORING_OUTCOME: &str = v1_path!(
            "/collections/authoring-operations/{operation_id}/outcome"
        );
        pub const AUTHORING_RESOLVE: &str = v1_path!(
            "/collections/authoring-operations/{operation_id}/resolve"
        );
        pub const LIVE_CREATE_FROM_PROPOSAL: &str =
            v1_path!("/collections/live:create-from-proposal");
        pub const LIVE_CREATION_REQUEST: &str =
            v1_path!("/collections/live-creation-requests/{request_id}");
        pub const COLLECTION: &str = v1_path!("/collections");
        pub const MANUAL_CREATE_ONCE: &str =
            v1_path!("/collections/manual:create-once");
        pub const ITEM: &str = v1_path!("/collections/{collection_id}");
        pub const ITEMS: &str = v1_path!("/collections/{collection_id}/items");
        pub const ARCHIVE: &str =
            v1_path!("/collections/{collection_id}/archive");
        pub const MANUAL_ADD_ITEMS: &str =
            v1_path!("/collections/{collection_id}/items:manual-add");
        pub const MANUAL_REMOVE_ITEMS: &str =
            v1_path!("/collections/{collection_id}/items:manual-remove");
        pub const MANUAL_REORDER_ITEMS: &str =
            v1_path!("/collections/{collection_id}/items:reorder");
        pub const RULE_VALIDATE: &str = v1_path!("/collections/rules:validate");
        pub const RULE_PREVIEW: &str = v1_path!("/collections/rules:preview");
        pub const RULE_REFRESH: &str =
            v1_path!("/collections/{collection_id}/rule:refresh");

        pub mod tmdb {
            pub const IMPORT: &str = v1_path!("/collections/tmdb/import");
            pub const LIST: &str = v1_path!("/collections/tmdb/lists");
        }
    }

    pub mod shelves {
        pub const PLACEMENTS: &str = v1_path!("/shelves/placements");
        pub const PIN_PLACEMENT: &str = v1_path!("/shelves/placements:pin");
        pub const REORDER_PLACEMENTS: &str =
            v1_path!("/shelves/placements:reorder");
    }

    pub mod intelligence {
        pub const LIBRARY_OVERVIEW: &str =
            v1_path!("/intelligence/libraries/overview");
        pub const FACETS: &str = v1_path!("/intelligence/facets");
        pub const CANDIDATE_SEARCH: &str =
            v1_path!("/intelligence/candidates:search");
        pub const TIMED_TEXT_SEARCH: &str =
            v1_path!("/intelligence/timed-text:search");
        pub const ARTIFACT_LIST: &str = v1_path!("/intelligence/artifacts");
        pub const ARTIFACT_SEARCH: &str =
            v1_path!("/intelligence/artifacts:search");
        pub const ARTIFACT_DETAIL: &str =
            v1_path!("/intelligence/artifacts/{artifact_id}");
        pub const ITEM_CONTEXT: &str =
            v1_path!("/intelligence/items/{media_id}/context");
        pub const RELATED_CONTEXT: &str =
            v1_path!("/intelligence/items/{media_id}/related");
        pub const RUN_START: &str = v1_path!("/intelligence/runs");
        pub const RUN_STATUS: &str = v1_path!("/intelligence/runs/{run_id}");
        pub const RUN_CANCEL: &str =
            v1_path!("/intelligence/runs/{run_id}:cancel");
        pub const RUN_EVENTS: &str =
            v1_path!("/intelligence/runs/{run_id}/events");
        pub const RUN_AUDIT: &str =
            v1_path!("/intelligence/runs/{run_id}/audit");
        pub const DRAFT_ARTIFACT_LIST: &str = v1_path!("/intelligence/drafts");
        pub const DRAFT_ARTIFACT_DETAIL: &str =
            v1_path!("/intelligence/drafts/{artifact_id}");
        pub const PROVIDER_STATUS: &str =
            v1_path!("/intelligence/provider/status");
    }

    pub mod watch {
        pub const GLOBAL_QUERY: &str = v1_path!("/watch/global/query");
        pub const COMMANDS: &str = v1_path!("/watch/commands");
        pub const BULK: &str = v1_path!("/watch/bulk");
        pub const BULK_PREVIEW: &str = v1_path!("/watch/bulk/preview");
        pub const VIEWINGS: &str = v1_path!("/watch/viewings");
        pub const VIEWING_RENEW: &str =
            v1_path!("/watch/viewings/{viewing_id}/renew");
        pub const VIEWING_OBSERVATIONS: &str =
            v1_path!("/watch/viewings/{viewing_id}/observations");
        pub const UPDATE_PROGRESS: &str = v1_path!("/watch/progress");
        pub const STATE: &str = v1_path!("/watch/state");
        pub const CONTINUE: &str = v1_path!("/watch/continue");
        pub const CLEAR_PROGRESS: &str = v1_path!("/watch/progress/{media_id}");
        /// Mark or clear watched state for a movie logical or file media id.
        pub const MOVIE_WATCHED: &str =
            v1_path!("/watch/movies/{media_id}/watched");
        /// Mark or clear watched state for an episode logical or file media id.
        pub const EPISODE_WATCHED: &str =
            v1_path!("/watch/episodes/{media_id}/watched");
        /// Mark or clear watched state for every episode in a TMDB series.
        pub const SERIES_WATCHED: &str =
            v1_path!("/watch/series/{tmdb_series_id}/watched");
        // Identity-based TV helpers
        pub const SERIES_STATE: &str =
            v1_path!("/watch/series/{tmdb_series_id}");
        pub const SEASON_STATE: &str =
            v1_path!("/watch/series/{tmdb_series_id}/season/{season_number}");
        pub const SERIES_NEXT: &str =
            v1_path!("/watch/series/{tmdb_series_id}/next");
    }

    pub mod folders {
        pub const INVENTORY: &str = v1_path!("/folders/inventory/{library_id}");
        pub const PROGRESS: &str = v1_path!("/folders/progress/{library_id}");
    }

    pub mod libraries {
        pub const COLLECTION: &str = v1_path!("/libraries");
        pub const ITEM: &str = v1_path!("/libraries/{id}");
        pub const RESET: &str = v1_path!("/libraries/{id}/reset");
        pub const DISCOVERY: &str = v1_path!("/libraries/{id}/discovery");
        pub const MEDIA: &str = v1_path!("/libraries/{id}/media");
        pub const SORTED_IDS: &str = v1_path!("/libraries/{id}/sorted-ids");
        pub const INDEX_CAPABILITIES: &str =
            v1_path!("/libraries/indices/capabilities");
        pub const ALL_INDICES: &str = v1_path!("/libraries/indices/all");
        pub const SORTED_INDICES: &str =
            v1_path!("/libraries/{id}/indices/sorted");
        pub const FILTERED_INDICES: &str =
            v1_path!("/libraries/{id}/indices/filter");

        pub mod movie_batches {
            pub const COLLECTION: &str =
                v1_path!("/libraries/{id}/movie-batches");
            pub const ITEM: &str =
                v1_path!("/libraries/{id}/movie-batches/{batch_id}");
            /// Compare player cached movie batch versions against server records.
            pub const SYNC: &str =
                v1_path!("/libraries/{id}/movie-batches:sync");
            /// Fetch a subset of movie batches for the given library.
            pub const FETCH: &str =
                v1_path!("/libraries/{id}/movie-batches:fetch");
        }

        pub mod series_bundles {
            /// Fetch all series bundles for a library in one request.
            pub const COLLECTION: &str =
                v1_path!("/libraries/{id}/series-bundles");
            /// Fetch a single series bundle by (library_id, series_id).
            pub const ITEM: &str =
                v1_path!("/libraries/{id}/series-bundles/{series_id}");
            /// Compare player cached series bundle versions against server records.
            pub const SYNC: &str =
                v1_path!("/libraries/{id}/series-bundles:sync");
            /// Fetch a subset of series bundles for the given library.
            pub const FETCH: &str =
                v1_path!("/libraries/{id}/series-bundles:fetch");
        }

        pub mod scans {
            pub const START: &str = v1_path!("/libraries/{id}/scans:start");
            pub const RECOVERY_CAPABILITIES: &str =
                v1_path!("/libraries/{id}/scans:capabilities");
            pub const ACTIVE: &str = v1_path!("/libraries/{id}/scans:active");
            pub const RUN_STATUS: &str =
                v1_path!("/libraries/{id}/scans/{scan_id}");
            pub const START_COMMAND: &str =
                v1_path!("/libraries/{id}/scan-commands/{command_id}");
            pub const PAUSE: &str = v1_path!("/libraries/{id}/scans:pause");
            pub const RESUME: &str = v1_path!("/libraries/{id}/scans:resume");
            pub const CANCEL: &str = v1_path!("/libraries/{id}/scans:cancel");
        }
    }

    pub mod scan {
        pub const ACTIVE: &str = v1_path!("/scan/active");
        pub const HISTORY: &str = v1_path!("/scan/history");
        pub const PROGRESS: &str = v1_path!("/scan/progress");
        pub const EVENTS: &str = v1_path!("/scan/{id}/events");
        pub const PROGRESS_STREAM: &str = v1_path!("/scan/{id}/progress");
        pub const METRICS: &str = v1_path!("/scan/metrics");
        pub const CONFIG: &str = v1_path!("/scan/config");
    }

    pub mod events {
        pub const MEDIA: &str = v1_path!("/events/media");
    }

    pub mod transcripts {
        /// Enqueue transcript extraction refresh for a playable media item.
        pub const REFRESH: &str =
            v1_path!("/media/{type}/{id}/refresh-transcripts");
        /// Purge transcript sources and segment text for one library media item.
        pub const PURGE: &str = v1_path!(
            "/libraries/{library_id}/media/{type}/{id}/transcripts:purge"
        );
        /// Purge transcript text and enqueue extraction rebuild when possible.
        pub const REBUILD: &str = v1_path!(
            "/libraries/{library_id}/media/{type}/{id}/transcripts:rebuild"
        );
    }

    pub mod images {
        /// Refresh (invalidate) all cached images for a media item
        pub const REFRESH: &str = v1_path!("/media/{type}/{id}/refresh-images");
        /// Batch image readiness lookup (rkyv request/response).
        pub const MANIFEST: &str = v1_path!("/images/manifest");
        /// Image-instance compatibility endpoint; redirects to immutable blob when ready.
        pub const IID_ITEM: &str = v1_path!("/images/iid/{iid}");
        /// Immutable, content-addressed image blob (token is hex).
        pub const BLOB_ITEM: &str = v1_path!("/images/blob/{token}");
        /// SSE stream for image readiness notifications.
        pub const EVENTS: &str = v1_path!("/images/events");
    }

    pub mod stream {
        pub const PLAY: &str = v1_path!("/stream/{id}");
        pub const CUES: &str = v1_path!("/stream/{id}/cues");
        /// Asks how to play a file on a device (POST).
        pub const PLAYBACK: &str = v1_path!("/stream/{id}/playback");
        pub const PLAYBACK_ITEM: &str =
            v1_path!("/stream/{id}/playback/{playback}");
        pub const PLAYBACK_TICKET: &str = v1_path!("/stream/{id}/ticket");
        pub const REPORT_PROGRESS: &str =
            v1_path!("/stream/{media_type}/{id}/progress");
    }

    pub mod sync {
        pub const WEBSOCKET: &str = v1_path!("/sync/ws");
    }

    pub mod admin {
        pub mod playback_markers {
            pub const LIBRARY: &str =
                v1_path!("/admin/playback-markers/libraries/{library_id}");
            pub const STATUS: &str = v1_path!(
                "/admin/playback-markers/libraries/{library_id}/status"
            );
            pub const FILE: &str =
                v1_path!("/admin/playback-markers/files/{file_id}");
            pub const EDGE: &str =
                v1_path!("/admin/playback-markers/files/{file_id}/edge");
        }

        pub const USERS: &str = v1_path!("/admin/users");
        pub const USER_ITEM: &str = v1_path!("/admin/users/{id}");
        pub const USER_ROLES: &str = v1_path!("/admin/users/{id}/roles");
        pub const USER_SESSIONS: &str = v1_path!("/admin/users/{id}/sessions");
        /// Which libraries an account may see.
        pub const USER_CONTENT_ACCESS: &str =
            v1_path!("/admin/users/{id}/content-access");
        pub const REVOKE_SESSION: &str =
            v1_path!("/admin/users/{user_id}/sessions/{session_id}");
        pub const STATS: &str = v1_path!("/admin/stats");
        /// What people changed on the server.
        pub const CHANGES: &str = v1_path!("/admin/changes");

        pub const MEDIA_ROOT_BROWSER: &str =
            v1_path!("/admin/media/root-browser");
        /// Files and folders that scans could not use. Open to everybody who
        /// may scan, for the libraries they can see.
        pub const MEDIA_PROBLEMS: &str = v1_path!("/admin/media/problems");

        pub mod playback {
            pub const ACTIVITY: &str = v1_path!("/admin/playback");
            pub const LIMITS: &str = v1_path!("/admin/playback/limits");
            pub const TEST: &str = v1_path!("/admin/playback/test");
            pub const STOP: &str = v1_path!("/admin/playback/stop");
            pub const DEVICES: &str = v1_path!("/admin/playback/devices");
            pub const COVERAGE: &str =
                v1_path!("/admin/playback/devices/{device}/coverage");
        }

        pub mod dev {
            pub const RESET_CHECK: &str = v1_path!("/admin/dev/reset/check");
            pub const RESET_DATABASE: &str =
                v1_path!("/admin/dev/reset/database");
            pub const SEED: &str = v1_path!("/admin/dev/seed");
        }

        pub mod demo {
            pub const STATUS: &str = v1_path!("/admin/demo/status");
            pub const RESET: &str = v1_path!("/admin/demo/reset");
            pub const RESIZE: &str = v1_path!("/admin/demo/resize");
        }

        pub mod sessions {
            pub const REGISTER: &str = v1_path!("/admin/sessions/register");
            pub const REMOVE: &str = v1_path!("/admin/sessions/{device_id}");
        }

        pub mod security {
            pub const SETTINGS: &str =
                v1_path!("/admin/security/password-policy");
        }
    }

    pub mod roles {
        pub const LIST: &str = v1_path!("/roles");
        pub const PERMISSIONS: &str = v1_path!("/permissions");
        pub const USER_PERMISSIONS: &str = v1_path!("/users/{id}/permissions");
        pub const USER_ROLES: &str = v1_path!("/users/{id}/roles");
        pub const OVERRIDE_PERMISSION: &str =
            v1_path!("/users/{id}/permissions/override");
        pub const MY_PERMISSIONS: &str = v1_path!("/users/me/permissions");
    }
}

/// Helper utilities for working with route templates
pub mod utils {
    /// Replace a single path parameter (e.g. `"{id}"`) with the provided value.
    pub fn replace_param(
        route: &str,
        param: &str,
        value: impl AsRef<str>,
    ) -> String {
        route.replace(param, value.as_ref())
    }

    /// Replace multiple path parameters in order.
    pub fn replace_params(
        route: &str,
        params: &[(impl AsRef<str>, impl AsRef<str>)],
    ) -> String {
        let mut path = route.to_string();
        for (param, value) in params {
            path = path.replace(param.as_ref(), value.as_ref());
        }
        path
    }

    /// Append query parameters to the provided route.
    pub fn with_query(route: &str, params: &[(&str, &str)]) -> String {
        if params.is_empty() {
            return route.to_string();
        }

        let mut path =
            String::with_capacity(route.len() + 1 + params.len() * 8);
        path.push_str(route);
        path.push('?');

        for (i, (key, value)) in params.iter().enumerate() {
            if i > 0 {
                path.push('&');
            }
            path.push_str(key);
            path.push('=');
            path.push_str(value);
        }

        path
    }
}
