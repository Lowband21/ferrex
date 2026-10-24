//! Bounded native Home counts/windows on one authorized projection epoch.
use super::{CatalogReadConnection, catalog};
use crate::{
    api::{
        ApiResponse,
        types::{
            RATING_SCALE_FACTOR,
            collection_authoring::CollectionBrowseQuery,
            discovery::{
                DiscoveryPlaybackHint, DiscoveryWatchState,
                DiscoveryWatchSummary,
            },
            home_rows::*,
            media_cards::{MEDIA_CARDS_VERSION, ResolveMediaCardsRequest},
        },
    },
    application::lab_selection::canonical_hash,
    domain::{
        content_access::AuthorizedCorpus,
        watch::{WatchResumePolicy, WatchStatusFilter},
    },
    error::{MediaError, Result},
    query::types::{
        MediaFilters, MediaTypeFilter, SearchField, SortBy, SortCriteria,
        SortOrder,
    },
};
use ferrex_model::{EpisodeID, LibraryId, MediaID, MovieID, SeriesID};
use sqlx::{FromRow, PgPool, Postgres, QueryBuilder};
use std::collections::{HashMap, HashSet};
use tokio::time::Instant;
use uuid::Uuid;

const CONTINUE_SQL: &str = include_str!("home_continue.sql");
const IDENTITY_COLUMNS: &str = "e.kind,e.media_id,e.library_id,NULL::uuid target_id,NULL::boolean resume,NULL::real position,NULL::real duration,NULL::bigint last_watched";
// Keep the existing ASCII comparator independent of the database locale.
// Unicode titles were previously rejected; their normalization now comes from
// the maintained catalog key, with the same UTF-8 byte comparison profile.
const TITLE_ORDER_KEY: &str = "(CASE WHEN octet_length(e.title)=char_length(e.title) THEN lower(e.title COLLATE \"C\") ELSE e.title_key END) COLLATE \"C\"";

struct Window {
    request: HomeRowWindowRequest,
    scope: Vec<Uuid>,
    hash: String,
    profile: HomeRowOrderingProfile,
    unsupported: bool,
}

#[derive(FromRow)]
struct MemberRow {
    kind: String,
    media_id: Uuid,
    library_id: Uuid,
    target_id: Option<Uuid>,
    resume: Option<bool>,
    position: Option<f32>,
    duration: Option<f32>,
    last_watched: Option<i64>,
}

fn invalid(reason: &str) -> MediaError {
    MediaError::InvalidMedia(reason.into())
}

fn normalize(
    request: &ReadHomeRowsRequest,
    corpus: &AuthorizedCorpus,
) -> Result<Vec<Window>> {
    if request.schema_version != HOME_ROWS_VERSION {
        return Err(MediaError::Conflict(HOME_ROWS_UPGRADE_REQUIRED.into()));
    }
    if request.request_id.is_nil()
        || request.windows.is_empty()
        || request.windows.len() > HOME_ROWS_WINDOW_LIMIT
        || request
            .windows
            .iter()
            .map(|w| usize::from(w.limit))
            .sum::<usize>()
            > HOME_ROWS_MEMBER_LIMIT
    {
        return Err(invalid("home_rows_invalid_request"));
    }
    let mut windows = Vec::with_capacity(request.windows.len());
    let mut seen = HashSet::new();
    for mut window in request.windows.clone() {
        let (scope, profile, unsupported) = match window.row_key {
            HomeRowKey::Library {
                library_id,
                media_kind,
            } => {
                if library_id.0.is_nil() || !corpus.permits_library(library_id)
                {
                    return Err(MediaError::NotFound(
                        "home_row_scope_unavailable".into(),
                    ));
                }
                let kind = match media_kind {
                    HomeLibraryMediaKind::Movie => MediaTypeFilter::Movie,
                    HomeLibraryMediaKind::Series => MediaTypeFilter::Series,
                };
                let query =
                    window.query.get_or_insert_with(|| CollectionBrowseQuery {
                        filters: MediaFilters::default(),
                        search: None,
                        expression: None,
                        sort: SortCriteria::default(),
                    });
                query.filters.library_ids.sort();
                query.filters.library_ids.dedup();
                if query.filters.library_ids.is_empty() {
                    query.filters.library_ids.push(library_id.0);
                }
                if query.filters.library_ids != [library_id.0]
                    || query.filters.media_type.is_some_and(|v| v != kind)
                {
                    return Err(invalid("home_rows_invalid_scope"));
                }
                query.filters.media_type = Some(kind);
                let f = &mut query.filters;
                if f.genres.len() > 100
                    || f.genres
                        .iter()
                        .any(|v| v.trim().is_empty() || v.len() > 200)
                    || f.year_range
                        .is_some_and(|v| v.min > v.max || v.max > 9999)
                    || f.rating_range
                        .is_some_and(|v| v.min > v.max || v.max > 100)
                    || f.resolution_range.is_some_and(|v| v.min > v.max)
                    || matches!(f.watch_status,Some(WatchStatusFilter::RecentlyWatched{days}) if days==0 || days>36500)
                {
                    return Err(invalid("home_rows_invalid_filter_bounds"));
                }
                for genre in &mut f.genres {
                    *genre = genre.trim().to_lowercase();
                }
                f.genres.sort();
                f.genres.dedup();
                let mut unsupported = query.expression.is_some()
                    || query.sort.secondary.is_some()
                    || f.genres.iter().any(|v| !v.is_ascii());
                if let Some(search) = &mut query.search {
                    search.text = search.text.trim().to_owned();
                    search.fields.sort_by_key(|v| match v {
                        SearchField::Title => 0,
                        SearchField::Overview => 1,
                        SearchField::Cast => 2,
                        SearchField::Crew => 3,
                        SearchField::Genre => 4,
                        SearchField::All => 5,
                    });
                    search.fields.dedup();
                    if search.text.len() > 512 || search.fields.is_empty() {
                        return Err(invalid("home_rows_invalid_search"));
                    }
                    unsupported |= search.fuzzy
                        || !search.text.is_ascii()
                        || search.fields.iter().any(|v| {
                            !matches!(
                                v,
                                SearchField::Title | SearchField::Overview
                            )
                        });
                }
                // A supported empty search has no predicate. Canonicalize it
                // before duplicate detection; retain unsupported shapes.
                if !unsupported
                    && query.search.as_ref().is_some_and(|s| s.text.is_empty())
                {
                    query.search = None;
                }
                (
                    vec![library_id.0],
                    HomeRowOrderingProfile::LibraryQuery,
                    unsupported,
                )
            }
            key => {
                if window.query.is_some() {
                    return Err(invalid("home_rows_query_requires_library"));
                }
                (
                    corpus.library_ids().iter().map(|v| v.0).collect(),
                    if key == HomeRowKey::ContinueWatching {
                        HomeRowOrderingProfile::ContinueActivity
                    } else {
                        HomeRowOrderingProfile::RecentNewestKnown
                    },
                    false,
                )
            }
        };
        let hash = canonical_hash(&(
            window.row_key,
            &window.query,
            profile,
            HOME_ROWS_ORDER_REVISION,
        ))?;
        if !seen.insert(hash.clone()) {
            return Err(invalid("home_rows_duplicate_window"));
        }
        windows.push(Window {
            request: window,
            scope,
            hash,
            profile,
            unsupported,
        });
    }
    Ok(windows)
}

fn response(window: &Window) -> HomeRowWindowResponse {
    HomeRowWindowResponse {
        row_key: window.request.row_key,
        normalized_query: window.request.query.clone(),
        query_hash: window.hash.clone(),
        ordering_profile: window.profile,
        order_revision: HOME_ROWS_ORDER_REVISION,
        total: None,
        start: window.request.start,
        state: HomeRowWindowState::Failed,
        members: Vec::new(),
        error: None,
    }
}

fn unavailable(row: &mut HomeRowWindowResponse, state: HomeRowWindowState) {
    row.state = state;
    row.total = None;
    row.members.clear();
    row.error = Some(HomeRowWindowError {
        code: match state {
            HomeRowWindowState::Preparing => HOME_ROW_PREPARING,
            HomeRowWindowState::Unsupported => HOME_ROW_UNSUPPORTED,
            _ => HOME_ROW_FAILED,
        }
        .into(),
        retry_after_seconds: (state == HomeRowWindowState::Preparing)
            .then_some(HOME_ROW_RETRY_AFTER_SECONDS),
    });
}

fn recent_kind(key: HomeRowKey) -> Option<&'static str> {
    match key {
        HomeRowKey::RecentlyAddedMovies
        | HomeRowKey::RecentlyReleasedMovies => Some("movie"),
        HomeRowKey::RecentlyAddedSeries
        | HomeRowKey::RecentlyReleasedSeries => Some("series"),
        _ => None,
    }
}

/// Count and member selection use this identical parameterized eligibility.
fn projection_query(
    select: &str,
    window: &Window,
    account: Uuid,
) -> QueryBuilder<'static, Postgres> {
    let mut q = QueryBuilder::new(format!(
        "SELECT {select} FROM catalog_index_entries e JOIN catalog_index_ready r ON r.library_id=e.library_id AND r.storage_generation=e.generation "
    ));
    let filters = window.request.query.as_ref().map(|v| &v.filters);
    if filters.is_some_and(|v| v.watch_status.is_some()) {
        q.push(r#"CROSS JOIN (SELECT "#).push_bind(account).push(r#"::uuid id) watch_owner LEFT JOIN LATERAL (
    SELECT CASE WHEN ctx.global_watch_ready THEN coalesce(g.watched,false)
                ELSE direct.completed_at IS NOT NULL OR facts.completed_count=cardinality(e.watch_ids) END completed,
           CASE WHEN ctx.global_watch_ready THEN facts.ordinary_partial
                ELSE direct.completed_at IS NULL AND facts.completed_count<cardinality(e.watch_ids) AND (facts.started OR facts.completed_count>0) END in_progress,
           CASE WHEN ctx.global_watch_ready THEN NOT coalesce(g.any_watched,false) AND NOT facts.ordinary_partial
                ELSE direct.completed_at IS NULL AND cardinality(e.watch_ids)>0 AND NOT facts.started AND facts.completed_count=0 END unwatched,
           CASE WHEN ctx.global_watch_ready THEN g.last_completed_at ELSE GREATEST(direct.completed_at,facts.last_watched) END last_watched
    FROM (SELECT count(c.media_uuid) completed_count,coalesce(bool_or(p.position>0),false) started,
                 (coalesce(bool_or(p.position>0 AND c.media_uuid IS NULL),false) OR (e.kind='series' AND count(c.media_uuid)>0 AND count(c.media_uuid)<cardinality(e.watch_ids))) ordinary_partial,
                 max(GREATEST(c.completed_at,p.last_watched)) last_watched
          FROM unnest(e.watch_ids) wid
          LEFT JOIN user_completed_media c ON c.user_id=watch_owner.id AND c.media_uuid=wid AND c.media_type=CASE e.kind WHEN 'movie' THEN 0 ELSE 3 END
          LEFT JOIN user_watch_progress p ON p.user_id=watch_owner.id AND p.media_uuid=wid AND p.media_type=CASE e.kind WHEN 'movie' THEN 0 ELSE 3 END
          WHERE true) facts
    LEFT JOIN user_completed_media direct ON direct.user_id=watch_owner.id AND direct.media_uuid=e.media_id AND direct.media_type=CASE e.kind WHEN 'movie' THEN 0 ELSE 1 END
    JOIN catalog_index_watch_sequence ctx ON ctx.account_id=watch_owner.id
    LEFT JOIN LATERAL (
        SELECT bool_and(coalesce(state.is_watched,false)) watched,bool_or(coalesce(state.is_watched,false)) any_watched,max(state.last_completed_at) last_completed_at
        FROM (SELECT DISTINCT CASE
          WHEN e.kind='movie' AND mr.tmdb_id>0 THEN 'v1:tmdb:movie:'||mr.tmdb_id
          WHEN e.kind='series' AND er.tmdb_series_id>0 AND er.season_number>=0 AND er.episode_number>=0
            THEN 'v1:tmdb:episode:'||er.tmdb_series_id||':'||er.season_number||':'||er.episode_number
          END canonical_key
          FROM unnest(e.watch_ids) wid
          LEFT JOIN movie_references mr ON e.kind='movie' AND mr.id=wid AND mr.library_id=e.library_id
          LEFT JOIN episode_references er ON e.kind='series' AND er.id=wid AND er.series_id=e.media_id
        ) keys LEFT JOIN user_global_watch_state state ON state.owner_id=watch_owner.id AND state.canonical_media_key=keys.canonical_key
        WHERE ctx.global_watch_ready AND true
    ) g ON true
) w ON true
"#);
    }
    q.push("WHERE e.library_id=ANY(")
        .push_bind(window.scope.clone())
        .push(") ");
    let kind = recent_kind(window.request.row_key).or_else(|| {
        match window.request.row_key {
            HomeRowKey::Library {
                media_kind: HomeLibraryMediaKind::Movie,
                ..
            } => Some("movie"),
            HomeRowKey::Library {
                media_kind: HomeLibraryMediaKind::Series,
                ..
            } => Some("series"),
            _ => None,
        }
    });
    if let Some(kind) = kind {
        q.push("AND e.kind=").push_bind(kind);
    }
    if let Some(query) = &window.request.query {
        let f = &query.filters;
        if !f.genres.is_empty() {
            q.push(" AND e.genres && ").push_bind(f.genres.clone());
        }
        if let Some(v) = f.year_range {
            q.push(" AND e.release_year BETWEEN ")
                .push_bind(i32::from(v.min))
                .push(" AND ")
                .push_bind(i32::from(v.max));
        }
        if let Some(v) = f.rating_range {
            q.push(" AND e.rating::real BETWEEN ")
                .push_bind(v.min as f32 / RATING_SCALE_FACTOR as f32)
                .push(" AND ")
                .push_bind(v.max as f32 / RATING_SCALE_FACTOR as f32);
        }
        if let Some(v) = f.resolution_range {
            q.push(" AND e.resolution BETWEEN ")
                .push_bind(i32::from(v.min))
                .push(" AND ")
                .push_bind(i32::from(v.max));
        }
        if let Some(watch) = &f.watch_status {
            match watch {
                WatchStatusFilter::RecentlyWatched { days } => {
                    q.push(" AND w.last_watched/1000>=extract(epoch FROM now())::bigint-").push_bind(i64::from(*days)*86400);
                }
                WatchStatusFilter::Completed => {
                    q.push(" AND w.completed");
                }
                WatchStatusFilter::InProgress => {
                    q.push(" AND w.in_progress");
                }
                WatchStatusFilter::Unwatched => {
                    q.push(" AND w.unwatched");
                }
            }
        }
        if let Some(search) = &query.search {
            if !search.text.is_empty() {
                let pattern = format!(
                    "%{}%",
                    search
                        .text
                        .to_lowercase()
                        .replace('\\', "\\\\")
                        .replace('%', "\\%")
                        .replace('_', "\\_")
                );
                q.push(" AND (");
                let title = search.fields.contains(&SearchField::Title);
                if title {
                    q.push("lower(e.title COLLATE \"C\") LIKE ")
                        .push_bind(pattern.clone())
                        .push(" ESCAPE E'\\\\'");
                }
                if search.fields.contains(&SearchField::Overview) {
                    if title {
                        q.push(" OR ");
                    }
                    q.push("lower(e.overview COLLATE \"C\") LIKE ")
                        .push_bind(pattern)
                        .push(" ESCAPE E'\\\\'");
                }
                q.push(")");
            }
        }
    }
    q
}

fn library_order(query: &CollectionBrowseQuery) -> String {
    let expr = match query.sort.primary {
        SortBy::Title => TITLE_ORDER_KEY,
        SortBy::DateAdded => "e.discovered_at",
        SortBy::CreatedAt => "coalesce(e.created_at,e.discovered_at)",
        SortBy::ReleaseDate => "e.home_release_date",
        SortBy::Rating => "e.rating::real",
        SortBy::Popularity => "e.popularity::real",
        SortBy::Runtime => {
            "CASE WHEN e.kind='movie' AND e.runtime BETWEEN 0 AND 4294967295 THEN e.runtime END"
        }
        SortBy::Bitrate => {
            "CASE WHEN e.kind='movie' AND e.bitrate>=0 THEN e.bitrate END"
        }
        SortBy::FileSize => {
            "CASE WHEN e.kind='movie' AND e.file_size>=0 THEN e.file_size END"
        }
        SortBy::ContentRating => {
            "nullif(btrim(e.content_rating,E' \\t\\n\\r\\013\\014'),'') COLLATE \"C\""
        }
        SortBy::Resolution => {
            "CASE WHEN e.kind='movie' AND e.resolution>=0 THEN e.resolution END"
        }
        // The native comparator returns None for both user-context sorts.
        SortBy::LastWatched | SortBy::WatchProgress => {
            return format!("{TITLE_ORDER_KEY} ASC,e.media_id ASC");
        }
    };
    let direction = if query.sort.order == SortOrder::Descending {
        "DESC NULLS FIRST"
    } else {
        "ASC NULLS LAST"
    };
    format!("{expr} {direction},{TITLE_ORDER_KEY} ASC,e.media_id ASC")
}

async fn comparator_supported(
    connection: &mut CatalogReadConnection,
    window: &Window,
) -> Result<bool> {
    let Some(query) = &window.request.query else {
        return Ok(true);
    };
    // Unicode titles use the authoritative catalog title_key under the existing
    // C comparison profile. Remaining native-only scalar/filter parity boundaries
    // are checked before filtering so a predicate cannot hide one.
    let mut q: QueryBuilder<'static, Postgres> = QueryBuilder::new(
        "SELECT 1 FROM catalog_index_entries e JOIN catalog_index_ready r ON r.library_id=e.library_id AND r.storage_generation=e.generation WHERE e.library_id=ANY(",
    );
    q.push_bind(window.scope.clone())
        .push(") AND e.kind=")
        .push_bind(
            if query.filters.media_type == Some(MediaTypeFilter::Movie) {
                "movie"
            } else {
                "series"
            },
        );
    q.push(" AND (current_setting('server_encoding')<>'UTF8'");
    if query
        .search
        .as_ref()
        .is_some_and(|s| s.fields.contains(&SearchField::Title))
    {
        // Sorting can use the catalog key, but the retained Title predicate
        // still uses C lowercase. Even ASCII input can differ for Unicode titles
        // (for example `k` against the Kelvin sign), so keep that boundary explicit.
        q.push(" OR octet_length(e.title)<>char_length(e.title)");
    }
    if query.sort.primary == SortBy::ContentRating {
        q.push(
            " OR octet_length(e.content_rating)<>char_length(e.content_rating)",
        );
    }
    if query.sort.primary == SortBy::ReleaseDate
        || query.filters.year_range.is_some()
    {
        // The strict Home scalar cannot establish native Library parsing for
        // a source accepted only by PostgreSQL's more permissive date parser.
        q.push(" OR e.release_date IS DISTINCT FROM e.home_release_date");
    }
    if matches!(query.sort.primary, SortBy::Rating | SortBy::Popularity) {
        q.push(if query.sort.primary == SortBy::Rating {
            " OR e.rating='NaN'::float8"
        } else {
            " OR e.popularity='NaN'::float8"
        });
    }
    if query
        .search
        .as_ref()
        .is_some_and(|s| s.fields.contains(&SearchField::Overview))
    {
        q.push(" OR octet_length(e.overview)<>char_length(e.overview)");
    }
    if !query.filters.genres.is_empty() {
        q.push(" OR EXISTS(SELECT 1 FROM unnest(e.genres) genre WHERE octet_length(genre)<>char_length(genre))");
    }
    q.push(") LIMIT 1");
    Ok(q.build_query_scalar::<i32>()
        .fetch_optional(&mut **connection)
        .await?
        .is_none())
}

/// A Continue page row carrying the whole row's total next to its member
/// columns, so one statement answers both the count and the window.
#[derive(FromRow)]
struct ContinuePageRow {
    #[sqlx(flatten)]
    member: MemberRow,
    total: i64,
}

async fn continue_total(
    connection: &mut CatalogReadConnection,
    window: &Window,
    account: Uuid,
    policy: WatchResumePolicy,
) -> Result<i64> {
    Ok(sqlx::query_scalar(&format!(
        "{CONTINUE_SQL} SELECT count(*) FROM continue_items"
    ))
    .bind(account)
    .bind(&window.scope)
    .bind(policy.resume_min_position_seconds)
    .bind(policy.resume_min_progress_ratio)
    .bind(policy.resume_min_remaining_seconds)
    .bind(policy.completion_threshold)
    .fetch_one(&mut **connection)
    .await?)
}

/// Continue is the one row whose count and page share the expensive
/// `continue_items` chain, so the page statement also reports the total with
/// `count(*) OVER ()` (evaluated before ORDER BY/LIMIT/OFFSET, hence the
/// full-row count). A page past the end returns no rows and carries no total;
/// that case and `limit == 0` use the count-only statement.
async fn continue_count_and_window(
    connection: &mut CatalogReadConnection,
    window: &Window,
    account: Uuid,
    policy: WatchResumePolicy,
    deadline: Instant,
) -> Result<(i64, Vec<MemberRow>)> {
    let (start, limit) = (window.request.start, window.request.limit);
    if limit > 0 {
        connection.statement_budget(deadline).await?;
        let rows = sqlx::query_as::<_,ContinuePageRow>(&format!("{CONTINUE_SQL} SELECT kind,media_id,library_id,target_id,resume,position,duration,last_watched,count(*) OVER () AS total FROM continue_items ORDER BY last_watched DESC,CASE kind WHEN 'movie' THEN 0 ELSE 1 END,media_id,library_id LIMIT $7 OFFSET $8"))
            .bind(account).bind(&window.scope)
            .bind(policy.resume_min_position_seconds).bind(policy.resume_min_progress_ratio)
            .bind(policy.resume_min_remaining_seconds).bind(policy.completion_threshold)
            .bind(i64::from(limit)).bind(i64::from(start))
            .fetch_all(&mut **connection).await?;
        if let Some(first) = rows.first() {
            let total = first.total;
            return Ok((
                total,
                rows.into_iter().map(|row| row.member).collect(),
            ));
        }
        if start == 0 {
            // An empty first page is an empty row.
            return Ok((0, Vec::new()));
        }
    }
    connection.statement_budget(deadline).await?;
    Ok((
        continue_total(connection, window, account, policy).await?,
        Vec::new(),
    ))
}

async fn count_and_window(
    connection: &mut CatalogReadConnection,
    window: &Window,
    corpus: &AuthorizedCorpus,
    policy: WatchResumePolicy,
    deadline: Instant,
) -> Result<(u32, Vec<MemberRow>)> {
    let account = corpus.account_id();
    if window.request.row_key == HomeRowKey::ContinueWatching {
        let (count, members) = continue_count_and_window(
            connection, window, account, policy, deadline,
        )
        .await?;
        let total =
            u32::try_from(count).map_err(|_| invalid(HOME_ROW_FAILED))?;
        return Ok((total, members));
    }
    connection.statement_budget(deadline).await?;
    let count: i64 = projection_query("count(*)", window, account)
        .build_query_scalar()
        .fetch_one(&mut **connection)
        .await?;
    let total = u32::try_from(count).map_err(|_| invalid(HOME_ROW_FAILED))?;
    let total = if recent_kind(window.request.row_key).is_some() {
        total.min(50)
    } else {
        total
    };
    if window.request.limit == 0 || window.request.start >= total {
        return Ok((total, Vec::new()));
    }
    let limit =
        u32::from(window.request.limit).min(total - window.request.start);
    connection.statement_budget(deadline).await?;
    let mut q = projection_query(IDENTITY_COLUMNS, window, account);
    q.push(" ORDER BY ");
    if let Some(query) = &window.request.query {
        q.push(library_order(query));
    } else {
        q.push(match window.request.row_key {
            HomeRowKey::RecentlyAddedMovies|HomeRowKey::RecentlyAddedSeries => "e.discovered_at DESC NULLS LAST,CASE e.kind WHEN 'movie' THEN 0 ELSE 1 END,e.media_id,e.library_id",
            _ => "e.home_release_date DESC NULLS LAST,CASE e.kind WHEN 'movie' THEN 0 ELSE 1 END,e.media_id,e.library_id",
        });
    }
    q.push(" LIMIT ")
        .push_bind(i64::from(limit))
        .push(" OFFSET ")
        .push_bind(i64::from(window.request.start));
    let members = q
        .build_query_as::<MemberRow>()
        .fetch_all(&mut **connection)
        .await?;
    Ok((total, members))
}

fn member(
    row: MemberRow,
    corpus: &AuthorizedCorpus,
    continuing: bool,
) -> Result<HomeRowMember> {
    let library_id = LibraryId(row.library_id);
    if row.media_id.is_nil() || !corpus.permits_library(library_id) {
        return Err(invalid(HOME_ROW_FAILED));
    }
    let media_id = match row.kind.as_str() {
        "movie" => MediaID::Movie(MovieID(row.media_id)),
        "series" => MediaID::Series(SeriesID(row.media_id)),
        _ => return Err(invalid(HOME_ROW_FAILED)),
    };
    let (watch, playback) = if continuing {
        let target = row
            .target_id
            .filter(|v| !v.is_nil())
            .ok_or_else(|| invalid(HOME_ROW_FAILED))?;
        let resume = row.resume.ok_or_else(|| invalid(HOME_ROW_FAILED))?;
        let position = row
            .position
            .filter(|v| v.is_finite() && *v >= 0.0)
            .ok_or_else(|| invalid(HOME_ROW_FAILED))?;
        let duration = row
            .duration
            .filter(|v| v.is_finite() && *v >= 0.0)
            .ok_or_else(|| invalid(HOME_ROW_FAILED))?;
        let (target, parent) = match media_id {
            MediaID::Movie(_) if target == row.media_id => {
                (MediaID::Movie(MovieID(target)), None)
            }
            MediaID::Series(id) => {
                (MediaID::Episode(EpisodeID(target)), Some(id))
            }
            _ => return Err(invalid(HOME_ROW_FAILED)),
        };
        let last = row.last_watched.ok_or_else(|| invalid(HOME_ROW_FAILED))?;
        (
            Some(DiscoveryWatchSummary {
                state: if resume {
                    DiscoveryWatchState::InProgress
                } else {
                    DiscoveryWatchState::Unwatched
                },
                progress: (duration > 0.0)
                    .then(|| (position / duration).clamp(0.0, 1.0)),
                position_seconds: Some(position),
                duration_seconds: Some(duration),
                // Canonical watch writers persist timestamp_millis(). Keep
                // that precision for SQL ordering; this DTO names seconds.
                last_watched_epoch_seconds: Some(last.div_euclid(1000)),
            }),
            Some(HomeRowPlaybackTarget {
                media_id: target,
                library_id,
                parent_series_id: parent,
                hint: if resume {
                    DiscoveryPlaybackHint::Resume
                } else {
                    DiscoveryPlaybackHint::NextEpisode
                },
                resume_position_seconds: resume.then_some(position),
            }),
        )
    } else {
        (None, None)
    };
    Ok(HomeRowMember {
        media_id,
        library_id,
        summary: None,
        watch,
        playback,
    })
}

/// Prepare authenticated JSON before releasing its single response fence.
/// The caller supplies the original deadline, including handler admission time.
pub async fn prepare(
    pool: &PgPool,
    corpus: &AuthorizedCorpus,
    request: ReadHomeRowsRequest,
    policy: WatchResumePolicy,
    deadline: Instant,
) -> Result<Vec<u8>> {
    tokio::time::timeout_at(
        deadline,
        prepare_transaction(pool, corpus, request, policy, deadline),
    )
    .await
    .map_err(|_| MediaError::Conflict(HOME_ROWS_TIMEOUT.into()))?
}

async fn prepare_transaction(
    pool: &PgPool,
    corpus: &AuthorizedCorpus,
    request: ReadHomeRowsRequest,
    policy: WatchResumePolicy,
    deadline: Instant,
) -> Result<Vec<u8>> {
    let windows = normalize(&request, corpus)?;
    let mut connection = CatalogReadConnection(Some(pool.acquire().await?));
    sqlx::query("BEGIN ISOLATION LEVEL READ COMMITTED")
        .execute(&mut *connection)
        .await?;
    connection.statement_budget(deadline).await?;
    catalog::lock_authority_on(&mut connection, corpus).await?;
    connection.statement_budget(deadline).await?;
    // Empty scope captures the shared epoch without throwing on one dirty
    // window and aborting the transaction needed for other Ready windows.
    let stamp = catalog::prepare_on(&mut connection, corpus, &[]).await?;
    if request.expected.as_ref().is_some_and(|v| *v != stamp) {
        return Err(MediaError::Conflict(HOME_ROWS_CHANGED.into()));
    }
    let mut results = Vec::with_capacity(windows.len());
    for window in &windows {
        let mut row = response(window);
        if window.unsupported {
            unavailable(&mut row, HomeRowWindowState::Unsupported);
            results.push(row);
            continue;
        }
        connection.statement_budget(deadline).await?;
        let dirty: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM unnest($1::uuid[]) scope(library_id) LEFT JOIN catalog_index_ready r USING(library_id) LEFT JOIN catalog_index_dirty d USING(library_id) WHERE r.library_id IS NULL OR d.library_id IS NOT NULL)").bind(&window.scope).fetch_one(&mut *connection).await?;
        if dirty {
            unavailable(&mut row, HomeRowWindowState::Preparing);
            results.push(row);
            continue;
        }
        sqlx::query("SAVEPOINT home_window")
            .execute(&mut *connection)
            .await?;
        let selected = async {
            connection.statement_budget(deadline).await?;
            if !comparator_supported(&mut connection, window).await? {
                return Ok(None);
            }
            let (total, values) = count_and_window(
                &mut connection,
                window,
                corpus,
                policy,
                deadline,
            )
            .await?;
            let members = values
                .into_iter()
                .map(|v| {
                    member(
                        v,
                        corpus,
                        window.request.row_key == HomeRowKey::ContinueWatching,
                    )
                })
                .collect::<Result<Vec<_>>>()?;
            Ok::<_, MediaError>(Some((total, members)))
        }
        .await;
        match selected {
            Ok(Some((total, members))) => {
                row.total = Some(total);
                row.state = if total == 0 {
                    HomeRowWindowState::Empty
                } else {
                    HomeRowWindowState::Ready
                };
                row.members = members;
            }
            Ok(None) => unavailable(&mut row, HomeRowWindowState::Unsupported),
            Err(MediaError::Database(sqlx::Error::Database(db)))
                if db.code().as_deref() == Some("57014") =>
            {
                return Err(MediaError::Conflict(HOME_ROWS_TIMEOUT.into()));
            }
            Err(MediaError::Database(sqlx::Error::Database(db)))
                if matches!(db.code().as_deref(), Some("40001" | "40P01")) =>
            {
                return Err(MediaError::Conflict(HOME_ROWS_CHANGED.into()));
            }
            Err(_) => {
                // Never continue a PostgreSQL transaction after a failed
                // statement without recovering its per-window savepoint.
                sqlx::query("ROLLBACK TO SAVEPOINT home_window")
                    .execute(&mut *connection)
                    .await?;
                connection.statement_budget(deadline).await?;
                unavailable(&mut row, HomeRowWindowState::Failed);
            }
        }
        sqlx::query("RELEASE SAVEPOINT home_window")
            .execute(&mut *connection)
            .await?;
        results.push(row);
    }
    // Resolve only the bounded selected cards, once, preserving identity
    // even if presentation is absent. Counts-only never enters this path.
    let mut seen = HashSet::new();
    let ids = results
        .iter()
        .flat_map(|r| r.members.iter())
        .map(|m| m.media_id)
        .filter(|id| seen.insert(*id))
        .collect::<Vec<_>>();
    if !ids.is_empty() {
        connection.statement_budget(deadline).await?;
        let cards = catalog::cards_prepared_on(
            &mut connection,
            ResolveMediaCardsRequest {
                schema_version: MEDIA_CARDS_VERSION,
                request_id: request.request_id,
                media_ids: ids,
                expected: None,
            },
            &corpus
                .library_ids()
                .iter()
                .map(|id| id.0)
                .collect::<Vec<_>>(),
            stamp.clone(),
        )
        .await?;
        let cards = cards
            .items
            .into_iter()
            .map(|c| (c.media_id, (c.library_id, c.summary)))
            .collect::<HashMap<_, _>>();
        for row in &mut results {
            for member in &mut row.members {
                let Some((owner, summary)) = cards.get(&member.media_id) else {
                    return Err(invalid(HOME_ROW_FAILED));
                };
                if *owner != Some(member.library_id) {
                    return Err(MediaError::Conflict(HOME_ROWS_CHANGED.into()));
                }
                member.summary = summary.clone();
            }
        }
    }
    let bytes = encode(ReadHomeRowsResponse {
        schema_version: HOME_ROWS_VERSION,
        request_id: request.request_id,
        stamp: stamp.clone(),
        windows: results,
    })?;
    connection.statement_budget(deadline).await?;
    catalog::verify_stamp_on(&mut connection, corpus, &stamp).await?;
    if Instant::now() >= deadline {
        return Err(MediaError::Conflict(HOME_ROWS_TIMEOUT.into()));
    }
    connection.finish("COMMIT").await?;
    Ok(bytes)
}

fn encode(response: ReadHomeRowsResponse) -> Result<Vec<u8>> {
    struct Writer {
        bytes: Vec<u8>,
        overflow: bool,
    }
    impl std::io::Write for Writer {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            if bytes.len()
                > HOME_ROWS_MAX_RESPONSE_BYTES.saturating_sub(self.bytes.len())
            {
                self.overflow = true;
                return Err(std::io::Error::other(
                    HOME_ROWS_RESPONSE_TOO_LARGE,
                ));
            }
            self.bytes.extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }
    let mut writer = Writer {
        bytes: Vec::new(),
        overflow: false,
    };
    let result =
        serde_json::to_writer(&mut writer, &ApiResponse::success(response));
    if writer.overflow {
        return Err(invalid(HOME_ROWS_RESPONSE_TOO_LARGE));
    }
    result?;
    Ok(writer.bytes)
}
