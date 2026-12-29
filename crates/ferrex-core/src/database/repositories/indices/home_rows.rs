//! Bounded native Home counts/windows on one authorized projection epoch.
use super::{CatalogReadConnection, Finish, catalog};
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
use sqlx::PgPool;
use std::collections::{HashMap, HashSet};
use tokio::time::Instant;
use uuid::Uuid;

/// Emits `$cb!($pre <Continue CTE> $post)`. The CTE is a byte-identical copy
/// of `home_continue.sql` (which plan evidence tests include by path; a unit
/// test below keeps the two equal) so each statement is a compile-checked
/// literal. `$1` account, `$2` permitted libraries, `$3` position, `$4` ratio,
/// `$5` remaining, `$6` completion.
macro_rules! continue_sql {
    ($($cb:ident)::+ !($($pre:tt)*) ($($post:tt)*)) => {
        $($cb)::+!($($pre)* r#"-- Set-based Continue identity/target eligibility. No summary or rich metadata.
-- $1 account, $2 permitted libraries, $3 position, $4 ratio, $5 remaining,
-- $6 completion: all thresholds are captured from WatchResumePolicy once.
WITH permitted AS (
    SELECT e.kind,e.media_id,e.library_id
    FROM catalog_index_entries e
    JOIN catalog_index_ready r
      ON r.library_id=e.library_id AND r.storage_generation=e.generation
    WHERE e.library_id=ANY($2::uuid[])
), movie_aliases AS (
    SELECT mr.id media_id,mr.library_id,w.position,w.duration,w.last_watched,
           true logical,w.media_uuid alias_id
    FROM user_resume_movies w
    JOIN movie_references mr ON mr.id=w.media_uuid
    JOIN media_files f ON f.id=mr.file_id AND f.media_id=mr.id
      AND f.library_id=mr.library_id AND f.media_type='movie'
      AND f.is_available AND f.tombstoned_at IS NULL
    JOIN permitted p ON p.kind='movie' AND p.media_id=mr.id
      AND p.library_id=mr.library_id
    WHERE w.user_id=$1 AND w.media_type=0
    UNION ALL
    SELECT mr.id,mr.library_id,w.position,w.duration,w.last_watched,
           false,w.media_uuid
    FROM user_resume_movies w
    JOIN media_files f ON f.id=w.media_uuid AND f.media_type='movie'
      AND f.is_available AND f.tombstoned_at IS NULL
    JOIN movie_references mr ON mr.file_id=f.id AND mr.id=f.media_id
      AND mr.library_id=f.library_id
    JOIN permitted p ON p.kind='movie' AND p.media_id=mr.id
      AND p.library_id=mr.library_id
    WHERE w.user_id=$1 AND w.media_type=0
), movie_latest AS (
    SELECT DISTINCT ON (media_id,library_id) * FROM movie_aliases
    ORDER BY media_id,library_id,last_watched DESC,logical DESC,alias_id
), episode_history AS (
    SELECT er.series_id,er.id episode_id,s.library_id,er.file_id,
           er.discovered_at,ues.position,ues.duration,ues.last_watched,
           ues.is_completed
    FROM ferrex.episode_resume_history ues
    JOIN episode_references er ON er.id=ues.episode_id
    JOIN series s ON s.id=er.series_id
    JOIN season_references sr ON sr.id=er.season_id
      AND sr.series_id=s.id AND sr.library_id=s.library_id
      AND sr.season_number=er.season_number AND sr.tmdb_series_id IS NOT DISTINCT FROM er.tmdb_series_id
    JOIN permitted p ON p.kind='series' AND p.media_id=s.id
      AND p.library_id=s.library_id
    WHERE ues.user_id=$1
), series_activity AS (
    SELECT series_id,library_id,bool_or(is_completed) has_completed,
      max(last_watched) FILTER (WHERE is_completed OR (
        duration>0 AND duration<'Infinity'::real
        AND position>=0 AND position<'Infinity'::real AND (
          position/nullif(duration,0)>=$6::real OR (
            position>=$3::real AND position/nullif(duration,0)>=$4::real
            AND duration-position>=$5::real
            AND position/nullif(duration,0)<$6::real)))) last_watched
    FROM episode_history GROUP BY series_id,library_id
), resume_ranked AS (
    SELECT h.*,row_number() OVER (PARTITION BY h.series_id,h.library_id
      ORDER BY h.last_watched DESC,h.discovered_at,h.episode_id) ranking
    FROM episode_history h
    JOIN media_files f ON f.id=h.file_id AND f.library_id=h.library_id
      AND (f.media_id=h.episode_id OR EXISTS (SELECT 1 FROM episode_file_memberships m WHERE m.file_id=f.id AND m.episode_id=h.episode_id)) AND f.media_type='episode'
      AND f.is_available AND f.tombstoned_at IS NULL
    WHERE NOT h.is_completed AND h.duration>0
      AND h.duration<'Infinity'::real AND h.position<'Infinity'::real
      AND h.position>=$3::real
      AND h.position/nullif(h.duration,0)>=$4::real
      AND h.duration-h.position>=$5::real
      AND h.position/nullif(h.duration,0)<$6::real
), next_ranked AS (
    SELECT er.series_id,s.library_id,er.id episode_id,
      row_number() OVER (PARTITION BY er.series_id,s.library_id
        ORDER BY ranked.priority NULLS LAST,er.season_number,er.episode_number,er.discovered_at,er.id) ranking
    FROM series_activity a
    JOIN series s ON s.id=a.series_id AND s.library_id=a.library_id
    JOIN episode_references er ON er.series_id=s.id
    JOIN season_references sr ON sr.id=er.season_id
      AND sr.series_id=s.id AND sr.library_id=s.library_id
      AND sr.season_number=er.season_number AND sr.tmdb_series_id IS NOT DISTINCT FROM er.tmdb_series_id
    JOIN media_files f ON f.id=er.file_id AND (f.media_id=er.id OR EXISTS (SELECT 1 FROM episode_file_memberships m WHERE m.file_id=f.id AND m.episode_id=er.id))
      AND f.library_id=s.library_id AND f.media_type='episode'
      AND f.is_available AND f.tombstoned_at IS NULL
    LEFT JOIN ferrex.episode_resume_history ues ON ues.user_id=$1 AND ues.episode_id=er.id
    LEFT JOIN ferrex.profile_ranks($1) ranked ON ranked.id=er.id
    WHERE a.has_completed AND ues.is_completed IS DISTINCT FROM true
      AND coalesce(ranked.included,true)
), continue_items AS (
    SELECT 'movie'::text kind,media_id,library_id,media_id target_id,
      true resume,position,duration,last_watched
    FROM movie_latest
    WHERE duration>0 AND duration<'Infinity'::real
      AND position<'Infinity'::real AND position>=$3::real
      AND position/nullif(duration,0)>=$4::real
      AND duration-position>=$5::real
      AND position/nullif(duration,0)<$6::real
    UNION ALL
    SELECT 'series',a.series_id,a.library_id,
      coalesce(r.episode_id,n.episode_id),r.episode_id IS NOT NULL,
      coalesce(r.position,0)::real,coalesce(r.duration,0)::real,a.last_watched
    FROM series_activity a
    LEFT JOIN resume_ranked r ON r.series_id=a.series_id
      AND r.library_id=a.library_id AND r.ranking=1
    LEFT JOIN next_ranked n ON n.series_id=a.series_id
      AND n.library_id=a.library_id AND n.ranking=1
    WHERE a.last_watched IS NOT NULL
      AND coalesce(r.episode_id,n.episode_id) IS NOT NULL
)
"# $($post)*)
    };
}

/// Count and member selection use this identical parameterized eligibility.
/// `$1` permitted libraries and `$2` kind. Library rows add the normalized
/// filters as nullable binds: `$3` genres, `$4`/`$5` year, `$6`/`$7` rating,
/// `$8`/`$9` resolution, `$10` search pattern with `$11` title and `$12`
/// overview fields, $13 selected ratings and $14 rating order. Ordered Library members bind `$15` sort key, `$16`
/// descending, `$17` limit and `$18` offset. A watch filter joins the
/// per-entry watch facts and takes its owner, mode and recent-window seconds
/// from the placeholders it is given, numbered after the others.
///
/// The title order key keeps the existing ASCII comparator independent of the
/// database locale. Unicode titles were previously rejected; their
/// normalization now comes from the maintained catalog key, with the same
/// UTF-8 byte comparison profile. Each sort key has one term per direction
/// that is NULL unless `$15`/`$16` select it, so the selected term orders
/// exactly as the former `<key> <direction>,<title> ASC,e.media_id ASC`.
macro_rules! projection {
    (count, $($rest:tt)*) => {
        projection!(@select r#"count(*) AS "count!""#, $($rest)*)
    };
    (members, $($rest:tt)*) => {
        projection!(@select r#"e.kind AS "kind!",e.media_id AS "media_id!",e.library_id AS "library_id!",NULL::uuid AS "target_id?",NULL::boolean AS "resume?",NULL::real AS "position?",NULL::real AS "duration?",NULL::bigint AS "last_watched?""#, $($rest)*)
    };
    (ordered_members, library $(watch($owner:tt, $mode:tt, $seconds:tt))?, $mac:ident $([$record:ident])? !( $($arg:expr),* $(,)?)) => {
        projection!(members, library $(watch($owner, $mode, $seconds))?, $mac $([$record])? !(r#" ORDER BY (CASE WHEN $15::text='title' AND NOT $16::bool THEN (CASE WHEN octet_length(e.title)=char_length(e.title) THEN lower(e.title COLLATE "C") ELSE e.title_key END) COLLATE "C" END) COLLATE "C" ASC NULLS LAST,
(CASE WHEN $15::text='title' AND $16::bool THEN (CASE WHEN octet_length(e.title)=char_length(e.title) THEN lower(e.title COLLATE "C") ELSE e.title_key END) COLLATE "C" END) COLLATE "C" DESC NULLS FIRST,
CASE WHEN $15::text='date_added' AND NOT $16::bool THEN e.discovered_at END ASC NULLS LAST,
CASE WHEN $15::text='date_added' AND $16::bool THEN e.discovered_at END DESC NULLS FIRST,
CASE WHEN $15::text='created_at' AND NOT $16::bool THEN coalesce(e.created_at,e.discovered_at) END ASC NULLS LAST,
CASE WHEN $15::text='created_at' AND $16::bool THEN coalesce(e.created_at,e.discovered_at) END DESC NULLS FIRST,
CASE WHEN $15::text='release_date' AND NOT $16::bool THEN e.home_release_date END ASC NULLS LAST,
CASE WHEN $15::text='release_date' AND $16::bool THEN e.home_release_date END DESC NULLS FIRST,
CASE WHEN $15::text='rating' AND NOT $16::bool THEN e.rating::real END ASC NULLS LAST,
CASE WHEN $15::text='rating' AND $16::bool THEN e.rating::real END DESC NULLS FIRST,
CASE WHEN $15::text='popularity' AND NOT $16::bool THEN e.popularity::real END ASC NULLS LAST,
CASE WHEN $15::text='popularity' AND $16::bool THEN e.popularity::real END DESC NULLS FIRST,
CASE WHEN $15::text='runtime' AND NOT $16::bool THEN CASE WHEN e.kind='movie' AND e.runtime BETWEEN 0 AND 4294967295 THEN e.runtime END END ASC NULLS LAST,
CASE WHEN $15::text='runtime' AND $16::bool THEN CASE WHEN e.kind='movie' AND e.runtime BETWEEN 0 AND 4294967295 THEN e.runtime END END DESC NULLS FIRST,
CASE WHEN $15::text='bitrate' AND NOT $16::bool THEN CASE WHEN e.kind='movie' AND e.bitrate>=0 THEN e.bitrate END END ASC NULLS LAST,
CASE WHEN $15::text='bitrate' AND $16::bool THEN CASE WHEN e.kind='movie' AND e.bitrate>=0 THEN e.bitrate END END DESC NULLS FIRST,
CASE WHEN $15::text='file_size' AND NOT $16::bool THEN CASE WHEN e.kind='movie' AND e.file_size>=0 THEN e.file_size END END ASC NULLS LAST,
CASE WHEN $15::text='file_size' AND $16::bool THEN CASE WHEN e.kind='movie' AND e.file_size>=0 THEN e.file_size END END DESC NULLS FIRST,
CASE WHEN $15::text='content_rating' THEN CASE parental.label WHEN 'UNRATED' THEN 2 WHEN 'OTHER' THEN 1 ELSE 0 END END ASC,
CASE WHEN $15::text='content_rating' AND NOT $16::bool THEN array_position($14, parental.label) END ASC NULLS LAST,
CASE WHEN $15::text='content_rating' AND $16::bool THEN array_position($14, parental.label) END DESC NULLS LAST,
CASE WHEN $15::text='resolution' AND NOT $16::bool THEN CASE WHEN e.kind='movie' AND e.resolution>=0 THEN e.resolution END END ASC NULLS LAST,
CASE WHEN $15::text='resolution' AND $16::bool THEN CASE WHEN e.kind='movie' AND e.resolution>=0 THEN e.resolution END END DESC NULLS FIRST,
(CASE WHEN octet_length(e.title)=char_length(e.title) THEN lower(e.title COLLATE "C") ELSE e.title_key END) COLLATE "C" ASC,e.media_id ASC LIMIT $17 OFFSET $18"# $(, $arg)*))
    };
    (@select $select:tt, recent, $mac:ident $([$record:ident])? !( $tail:tt $(, $arg:expr)* $(,)?)) => {
        sqlx::$mac!($($record,)? "SELECT " + $select + " FROM catalog_index_entries e JOIN catalog_index_ready r ON r.library_id=e.library_id AND r.storage_generation=e.generation WHERE e.library_id=ANY($1) AND e.kind=$2" + $tail $(, $arg)*)
    };
    (@select $select:tt, library $(watch($owner:tt, $mode:tt, $seconds:tt))?, $mac:ident $([$record:ident])? !( $tail:tt $(, $arg:expr)* $(,)?)) => {
        sqlx::$mac!(
            $($record,)?
            "SELECT " + $select + " FROM catalog_index_entries e JOIN catalog_index_ready r ON r.library_id=e.library_id AND r.storage_generation=e.generation"
                $( + " CROSS JOIN (SELECT " + $owner + r#"::uuid id) watch_owner LEFT JOIN LATERAL (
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
          WHEN e.kind='movie' THEN ferrex.film_watch_key(mr.tmdb_id,mr.local_watch_id)
          WHEN e.kind='series' AND er.season_number>=0 AND er.episode_number>=0
            THEN ferrex.episode_watch_key(er.tmdb_series_id,ws.local_watch_id,er.season_number,er.episode_number)
          END canonical_key
          FROM unnest(e.watch_ids) wid
          LEFT JOIN movie_references mr ON e.kind='movie' AND mr.id=wid AND mr.library_id=e.library_id
          LEFT JOIN episode_references er ON e.kind='series' AND er.id=wid AND er.series_id=e.media_id
          LEFT JOIN series ws ON ws.id=er.series_id AND ws.library_id=e.library_id
        ) keys LEFT JOIN user_global_watch_state state ON state.owner_id=watch_owner.id AND state.canonical_media_key=keys.canonical_key
        WHERE ctx.global_watch_ready AND true
    ) g ON true
) w ON true
"# )?
                + r#" CROSS JOIN LATERAL (
    SELECT upper(btrim(coalesce(e.content_rating, ''), E' \t\n\r\013\014') COLLATE "C") AS label
) rating
CROSS JOIN LATERAL (
    SELECT CASE
        WHEN rating.label IN ('', 'NR', 'NOT RATED', 'UNRATED') THEN 'UNRATED'
        WHEN rating.label = ANY($14::text[]) THEN rating.label
        ELSE 'OTHER'
    END AS label
) parental
 WHERE e.library_id=ANY($1) AND e.kind=$2 AND (cardinality($13::text[])=0 OR parental.label=ANY($13)) AND ($3::text[] IS NULL OR e.genres && $3) AND ($4::int4 IS NULL OR e.release_year BETWEEN $4 AND $5) AND ($6::real IS NULL OR e.rating::real BETWEEN $6 AND $7) AND ($8::int4 IS NULL OR e.resolution BETWEEN $8 AND $9) AND ($10::text IS NULL OR ($11::bool AND lower(e.title COLLATE "C") LIKE $10 ESCAPE E'\\') OR ($12::bool AND lower(e.overview COLLATE "C") LIKE $10 ESCAPE E'\\'))"#
                $( + " AND CASE " + $mode + "::text WHEN 'recent' THEN w.last_watched/1000>=extract(epoch FROM now())::bigint-" + $seconds + "::bigint WHEN 'completed' THEN w.completed WHEN 'in_progress' THEN w.in_progress WHEN 'unwatched' THEN w.unwatched END" )?
                + $tail
            $(, $arg)*
        )
    };
}

struct Window {
    request: HomeRowWindowRequest,
    scope: Vec<Uuid>,
    hash: String,
    profile: HomeRowOrderingProfile,
    unsupported: bool,
}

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
                f.content_ratings =
                    crate::api::types::filters::canonical_content_ratings(
                        &f.content_ratings,
                    )
                    .ok_or_else(|| {
                        invalid("home_rows_invalid_filter_bounds")
                    })?;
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

/// The normalized Library filters, bound as the nullable `$3..$12` of
/// [`projection!`].
struct LibraryFilters {
    genres: Option<Vec<String>>,
    content_ratings: Vec<String>,
    labels: Vec<String>,
    year: (Option<i32>, Option<i32>),
    rating: (Option<f32>, Option<f32>),
    resolution: (Option<i32>, Option<i32>),
    pattern: Option<String>,
    title: bool,
    overview: bool,
    /// Watch mode and the recent-window seconds (0 unless `recent`).
    watch: Option<(&'static str, i64)>,
}

impl LibraryFilters {
    fn new(query: &CollectionBrowseQuery) -> Self {
        let f = &query.filters;
        let (pattern, title, overview) = match &query.search {
            Some(search) if !search.text.is_empty() => (
                Some(format!(
                    "%{}%",
                    search
                        .text
                        .to_lowercase()
                        .replace('\\', "\\\\")
                        .replace('%', "\\%")
                        .replace('_', "\\_")
                )),
                search.fields.contains(&SearchField::Title),
                search.fields.contains(&SearchField::Overview),
            ),
            _ => (None, false, false),
        };
        Self {
            content_ratings: f.content_ratings.clone(),
            labels: crate::api::types::filters::PARENTAL_RATINGS
                .iter()
                .map(|label| label.to_string())
                .collect(),
            genres: (!f.genres.is_empty()).then(|| f.genres.clone()),
            year: f.year_range.map_or((None, None), |v| {
                (Some(i32::from(v.min)), Some(i32::from(v.max)))
            }),
            rating: f.rating_range.map_or((None, None), |v| {
                (
                    Some(v.min as f32 / RATING_SCALE_FACTOR as f32),
                    Some(v.max as f32 / RATING_SCALE_FACTOR as f32),
                )
            }),
            resolution: f.resolution_range.map_or((None, None), |v| {
                (Some(i32::from(v.min)), Some(i32::from(v.max)))
            }),
            pattern,
            title,
            overview,
            watch: f.watch_status.as_ref().map(|watch| match watch {
                WatchStatusFilter::RecentlyWatched { days } => {
                    ("recent", i64::from(*days) * 86400)
                }
                WatchStatusFilter::Completed => ("completed", 0),
                WatchStatusFilter::InProgress => ("in_progress", 0),
                WatchStatusFilter::Unwatched => ("unwatched", 0),
            }),
        }
    }
}

fn projection_kind(window: &Window) -> Result<&'static str> {
    recent_kind(window.request.row_key)
        .or(match window.request.row_key {
            HomeRowKey::Library {
                media_kind: HomeLibraryMediaKind::Movie,
                ..
            } => Some("movie"),
            HomeRowKey::Library {
                media_kind: HomeLibraryMediaKind::Series,
                ..
            } => Some("series"),
            _ => None,
        })
        // Continue never reaches the projection statements.
        .ok_or_else(|| invalid(HOME_ROW_FAILED))
}

/// The `$13` sort key of an ordered Library member statement. The native
/// comparator returns None for both user-context sorts, which select no key
/// and keep only the title/id tail.
fn library_sort_key(query: &CollectionBrowseQuery) -> &'static str {
    match query.sort.primary {
        SortBy::Title => "title",
        SortBy::DateAdded => "date_added",
        SortBy::CreatedAt => "created_at",
        SortBy::ReleaseDate => "release_date",
        SortBy::Rating => "rating",
        SortBy::Popularity => "popularity",
        SortBy::Runtime => "runtime",
        SortBy::Bitrate => "bitrate",
        SortBy::FileSize => "file_size",
        SortBy::ContentRating => "content_rating",
        SortBy::Resolution => "resolution",
        SortBy::LastWatched | SortBy::WatchProgress => "none",
    }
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
    let kind = if query.filters.media_type == Some(MediaTypeFilter::Movie) {
        "movie"
    } else {
        "series"
    };
    // Sorting can use the catalog key, but the retained Title predicate
    // still uses C lowercase. Even ASCII input can differ for Unicode titles
    // (for example `k` against the Kelvin sign), so keep that boundary explicit.
    let title = query
        .search
        .as_ref()
        .is_some_and(|s| s.fields.contains(&SearchField::Title));
    let content_rating = query.sort.primary == SortBy::ContentRating;
    // The strict Home scalar cannot establish native Library parsing for
    // a source accepted only by PostgreSQL's more permissive date parser.
    let release_date = query.sort.primary == SortBy::ReleaseDate
        || query.filters.year_range.is_some();
    let rating = query.sort.primary == SortBy::Rating;
    let popularity = query.sort.primary == SortBy::Popularity;
    let overview = query
        .search
        .as_ref()
        .is_some_and(|s| s.fields.contains(&SearchField::Overview));
    let genres = !query.filters.genres.is_empty();
    Ok(sqlx::query_scalar!(
        r#"SELECT 1 AS "one!" FROM catalog_index_entries e JOIN catalog_index_ready r ON r.library_id=e.library_id AND r.storage_generation=e.generation WHERE e.library_id=ANY($1) AND e.kind=$2 AND (current_setting('server_encoding')<>'UTF8' OR ($3::bool AND octet_length(e.title)<>char_length(e.title)) OR ($4::bool AND octet_length(e.content_rating)<>char_length(e.content_rating)) OR ($5::bool AND e.release_date IS DISTINCT FROM e.home_release_date) OR ($6::bool AND e.rating='NaN'::float8) OR ($7::bool AND e.popularity='NaN'::float8) OR ($8::bool AND octet_length(e.overview)<>char_length(e.overview)) OR ($9::bool AND EXISTS(SELECT 1 FROM unnest(e.genres) genre WHERE octet_length(genre)<>char_length(genre)))) LIMIT 1"#,
        &window.scope,
        kind,
        title,
        content_rating,
        release_date,
        rating,
        popularity,
        overview,
        genres,
    )
    .fetch_optional(&mut **connection)
    .await?
    .is_none())
}

async fn continue_total(
    connection: &mut CatalogReadConnection,
    window: &Window,
    account: Uuid,
    policy: WatchResumePolicy,
) -> Result<i64> {
    Ok(continue_sql!(sqlx::query_scalar!()(
        + r#" SELECT count(*) AS "count!" FROM continue_items"#,
        account,
        &window.scope,
        policy.resume_min_position_seconds,
        policy.resume_min_progress_ratio,
        policy.resume_min_remaining_seconds,
        policy.completion_threshold,
    ))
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
        let rows = continue_sql!(sqlx::query!()(
            + r#" SELECT kind AS "kind!",media_id AS "media_id!",library_id AS "library_id!",target_id AS "target_id?",resume AS "resume?",position AS "position?",duration AS "duration?",last_watched AS "last_watched?",count(*) OVER () AS "total!" FROM continue_items ORDER BY last_watched DESC,CASE kind WHEN 'movie' THEN 0 ELSE 1 END,media_id,library_id LIMIT $7 OFFSET $8"#,
            account,
            &window.scope,
            policy.resume_min_position_seconds,
            policy.resume_min_progress_ratio,
            policy.resume_min_remaining_seconds,
            policy.completion_threshold,
            i64::from(limit),
            i64::from(start),
        ))
        .fetch_all(&mut **connection)
        .await?;
        if let Some(first) = rows.first() {
            let total = first.total;
            return Ok((
                total,
                rows.into_iter()
                    .map(|row| MemberRow {
                        kind: row.kind,
                        media_id: row.media_id,
                        library_id: row.library_id,
                        target_id: row.target_id,
                        resume: row.resume,
                        position: row.position,
                        duration: row.duration,
                        last_watched: row.last_watched,
                    })
                    .collect(),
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
    let kind = projection_kind(window)?;
    let scope = &window.scope;
    let filters = window.request.query.as_ref().map(LibraryFilters::new);
    connection.statement_budget(deadline).await?;
    let count: i64 = match &filters {
        None => {
            projection!(count, recent, query_scalar!("", scope, kind))
                .fetch_one(&mut **connection)
                .await?
        }
        Some(f) => match f.watch {
            None => {
                projection!(
                    count,
                    library,
                    query_scalar!(
                        "",
                        scope,
                        kind,
                        f.genres.as_deref(),
                        f.year.0,
                        f.year.1,
                        f.rating.0,
                        f.rating.1,
                        f.resolution.0,
                        f.resolution.1,
                        f.pattern.as_deref(),
                        f.title,
                        f.overview,
                        &f.content_ratings,
                        &f.labels,
                    )
                )
                .fetch_one(&mut **connection)
                .await?
            }
            Some((mode, seconds)) => {
                projection!(
                    count,
                    library watch("$15", "$16", "$17"),
                    query_scalar!(
                        "",
                        scope,
                        kind,
                        f.genres.as_deref(),
                        f.year.0,
                        f.year.1,
                        f.rating.0,
                        f.rating.1,
                        f.resolution.0,
                        f.resolution.1,
                        f.pattern.as_deref(),
                        f.title,
                        f.overview,
                        &f.content_ratings,
                        &f.labels,
                        account,
                        mode,
                        seconds,
                    )
                )
                .fetch_one(&mut **connection)
                .await?
            }
        },
    };
    let total = u32::try_from(count).map_err(|_| invalid(HOME_ROW_FAILED))?;
    let total = if recent_kind(window.request.row_key).is_some() {
        total.min(50)
    } else {
        total
    };
    if window.request.limit == 0 || window.request.start >= total {
        return Ok((total, Vec::new()));
    }
    let limit = i64::from(
        u32::from(window.request.limit).min(total - window.request.start),
    );
    let start = i64::from(window.request.start);
    connection.statement_budget(deadline).await?;
    let members = match (&window.request.query, &filters) {
        (Some(query), Some(f)) => {
            let sort = library_sort_key(query);
            let descending = query.sort.order == SortOrder::Descending;
            match f.watch {
                None => projection!(
                    ordered_members,
                    library,
                    query_as[MemberRow]!(
                        scope,
                        kind,
                        f.genres.as_deref(),
                        f.year.0,
                        f.year.1,
                        f.rating.0,
                        f.rating.1,
                        f.resolution.0,
                        f.resolution.1,
                        f.pattern.as_deref(),
                        f.title,
                        f.overview,
                        &f.content_ratings,
                        &f.labels,
                        sort,
                        descending,
                        limit,
                        start,
                    )
                )
                .fetch_all(&mut **connection)
                .await?,
                Some((mode, seconds)) => projection!(
                    ordered_members,
                    library watch("$19", "$20", "$21"),
                    query_as[MemberRow]!(
                        scope,
                        kind,
                        f.genres.as_deref(),
                        f.year.0,
                        f.year.1,
                        f.rating.0,
                        f.rating.1,
                        f.resolution.0,
                        f.resolution.1,
                        f.pattern.as_deref(),
                        f.title,
                        f.overview,
                        &f.content_ratings,
                        &f.labels,
                        sort,
                        descending,
                        limit,
                        start,
                        account,
                        mode,
                        seconds,
                    )
                )
                .fetch_all(&mut **connection)
                .await?,
            }
        }
        _ => match window.request.row_key {
            HomeRowKey::RecentlyAddedMovies | HomeRowKey::RecentlyAddedSeries => {
                projection!(
                    members,
                    recent,
                    query_as[MemberRow]!(
                        " ORDER BY e.discovered_at DESC NULLS LAST,CASE e.kind WHEN 'movie' THEN 0 ELSE 1 END,e.media_id,e.library_id LIMIT $3 OFFSET $4",
                        scope,
                        kind,
                        limit,
                        start,
                    )
                )
                .fetch_all(&mut **connection)
                .await?
            }
            _ => projection!(
                members,
                recent,
                query_as[MemberRow]!(
                    " ORDER BY e.home_release_date DESC NULLS LAST,CASE e.kind WHEN 'movie' THEN 0 ELSE 1 END,e.media_id,e.library_id LIMIT $3 OFFSET $4",
                    scope,
                    kind,
                    limit,
                    start,
                )
            )
            .fetch_all(&mut **connection)
            .await?,
        },
    };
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
    sqlx::query!("BEGIN ISOLATION LEVEL READ COMMITTED")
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
        let dirty: bool = sqlx::query_scalar!(r#"SELECT EXISTS(SELECT 1 FROM unnest($1::uuid[]) scope(library_id) LEFT JOIN catalog_index_ready r USING(library_id) LEFT JOIN catalog_index_dirty d USING(library_id) WHERE r.library_id IS NULL OR d.library_id IS NOT NULL) AS "dirty!""#, &window.scope).fetch_one(&mut *connection).await?;
        if dirty {
            unavailable(&mut row, HomeRowWindowState::Preparing);
            results.push(row);
            continue;
        }
        sqlx::query!("SAVEPOINT home_window")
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
                sqlx::query!("ROLLBACK TO SAVEPOINT home_window")
                    .execute(&mut *connection)
                    .await?;
                connection.statement_budget(deadline).await?;
                unavailable(&mut row, HomeRowWindowState::Failed);
            }
        }
        sqlx::query!("RELEASE SAVEPOINT home_window")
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
    connection.finish(Finish::Commit).await?;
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

#[cfg(test)]
mod tests {
    /// Plan evidence tests include `home_continue.sql` by path; production
    /// runs the macro's literal copy, which must stay byte-identical.
    #[test]
    fn continue_sql_matches_home_continue_file() {
        continue_sql!(assert_eq!()(, include_str!("home_continue.sql")));
    }
}
