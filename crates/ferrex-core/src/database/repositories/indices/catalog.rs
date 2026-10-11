//! Connection-owned scalar index execution shared by All Browse and Save.
use crate::{
    api::types::{
        FilterIndicesRequest, catalog_indices::*, collection_authoring::*,
        media_cards::*,
    },
    application::lab_selection::canonical_hash,
    domain::{content_access::AuthorizedCorpus, watch::WatchStatusFilter},
    error::{MediaError, Result},
    query::types::*,
};
use ferrex_model::{LibraryId, MediaID, MovieID, SeriesID};
use sqlx::PgConnection;
use uuid::Uuid;

fn invalid(message: &str) -> MediaError {
    MediaError::InvalidMedia(message.into())
}
pub fn capabilities() -> CatalogIndicesCapabilities {
    CatalogIndicesCapabilities {
        schema_version: 1,
        all_libraries_v1: true,
        card_summaries_v1: true,
        library_scoped_indices_v1: true,
        supported_sorts: vec![
            SortBy::Title,
            SortBy::DateAdded,
            SortBy::CreatedAt,
            SortBy::ReleaseDate,
            SortBy::LastWatched,
            SortBy::Rating,
            SortBy::Runtime,
            SortBy::Popularity,
            SortBy::Bitrate,
            SortBy::FileSize,
            SortBy::ContentRating,
            SortBy::Resolution,
        ],
        supported_filter_modes: vec![
            "media_type",
            "genres_any",
            "year_range",
            "rating_range",
            "resolution_range",
            "watch_status",
            "title_overview_search",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect(),
        max_members: ALL_LIBRARY_INDEX_LIMIT,
    }
}
fn column(sort: SortBy) -> Result<&'static str> {
    Ok(match sort {
        SortBy::Title => "e.title_key",
        SortBy::DateAdded => "e.discovered_at",
        SortBy::CreatedAt => "e.created_at",
        SortBy::ReleaseDate => "e.release_date",
        SortBy::LastWatched => "w.last_watched",
        SortBy::Rating => "e.rating",
        SortBy::Runtime => "e.runtime",
        SortBy::Popularity => "e.popularity",
        SortBy::Bitrate => "e.bitrate",
        SortBy::FileSize => "e.file_size",
        SortBy::ContentRating => "e.content_rating",
        SortBy::Resolution => "e.resolution",
        SortBy::WatchProgress => {
            return Err(invalid(
                "unsupported combined index sort: watch_progress",
            ));
        }
    })
}
/// Only this explicit simple shape enters the indexed seam. General AST queries
/// and historical LibraryControls retain the expression evaluator.
pub fn validate(query: &CollectionBrowseQuery) -> Result<()> {
    if query.expression.is_some()
        || matches!(
            query.filters.media_type,
            Some(MediaTypeFilter::Season | MediaTypeFilter::Episode)
        )
    {
        return Err(invalid("unsupported combined index query shape"));
    }
    column(query.sort.primary)?;
    if let Some(sort) = query.sort.secondary {
        column(sort)?;
    }
    let f = &query.filters;
    if f.genres.len() > 100
        || f.genres
            .iter()
            .any(|v| v.trim().is_empty() || v.len() > 200)
        || f.year_range.is_some_and(|r| r.min > r.max || r.max > 9999)
        || f.rating_range.is_some_and(|r| r.min > r.max || r.max > 100)
        || f.resolution_range.is_some_and(|r| r.min > r.max)
        || matches!(f.watch_status,Some(WatchStatusFilter::RecentlyWatched{days}) if days==0 || days>36500)
    {
        return Err(invalid("invalid combined index filter bounds"));
    }
    if let Some(search) = &query.search {
        if search.fuzzy
            || search.text.len() > 512
            || search.fields.is_empty()
            || search.fields.iter().any(|f| {
                !matches!(f, SearchField::Title | SearchField::Overview)
            })
        {
            return Err(invalid("unsupported combined index search"));
        }
    }
    Ok(())
}
pub fn normalize(
    spec: &FilterIndicesRequest,
    corpus: &AuthorizedCorpus,
    library_id: Option<LibraryId>,
) -> Result<CollectionBrowseQuery> {
    let library_ids = match library_id {
        Some(id) if id.0.is_nil() || !corpus.permits_library(id) => {
            return Err(MediaError::NotFound("index_scope_unavailable".into()));
        }
        Some(id) => vec![id.0],
        None => corpus.library_ids().iter().map(|v| v.0).collect(),
    };
    let mut genres = spec
        .genres
        .iter()
        .map(|v| v.trim().to_lowercase())
        .collect::<Vec<_>>();
    genres.sort();
    genres.dedup();
    let query = CollectionBrowseQuery {
        expression: None,
        filters: MediaFilters {
            media_type: spec.media_type,
            watch_status: spec.watch_status.clone(),
            genres,
            year_range: spec.year_range,
            rating_range: spec.rating_range,
            resolution_range: spec.resolution_range,
            library_ids,
        },
        sort: SortCriteria {
            primary: spec.sort.unwrap_or(SortBy::Title),
            order: spec.order.unwrap_or(SortOrder::Ascending),
            secondary: None,
        },
        search: spec
            .search
            .as_ref()
            .map(|v| v.trim())
            .filter(|v| !v.is_empty())
            .map(|v| SearchQuery {
                text: v.to_owned(),
                fields: vec![SearchField::Title, SearchField::Overview],
                fuzzy: false,
            }),
    };
    validate(&query)?;
    Ok(query)
}
pub async fn prepare_on(
    connection: &mut PgConnection,
    corpus: &AuthorizedCorpus,
    scope: &[Uuid],
) -> Result<AllLibraryIndexStamp> {
    if scope
        .iter()
        .any(|id| !corpus.permits_library(LibraryId(*id)))
    {
        return Err(MediaError::NotFound("index_scope_unavailable".into()));
    }
    let catalog_sequence = sqlx::query_scalar!(
        r#"SELECT catalog_index_prepare($1) AS "sequence!""#,
        scope
    )
    .fetch_one(&mut *connection)
    .await?;
    let watch_sequence=sqlx::query_scalar!("SELECT sequence FROM catalog_index_watch_sequence WHERE account_id=$1 FOR SHARE",corpus.account_id()).fetch_optional(&mut *connection).await?.ok_or_else(||MediaError::Conflict("index_account_changed".into()))?;
    Ok(AllLibraryIndexStamp {
        account_id: corpus.account_id(),
        server_id: corpus.server_id(),
        policy_revision: corpus.policy_revision(),
        corpus_revision: corpus.corpus_revision(),
        catalog_sequence,
        watch_sequence,
    })
}
fn watches(query: &CollectionBrowseQuery) -> bool {
    query.filters.watch_status.is_some()
        || query.sort.primary == SortBy::LastWatched
        || query.sort.secondary == Some(SortBy::LastWatched)
}
struct Entry {
    kind: String,
    media_id: Uuid,
    library_id: Uuid,
}
struct Count {
    kind: String,
    total: i64,
}
pub async fn entries_on(
    connection: &mut PgConnection,
    corpus: &AuthorizedCorpus,
    query: &CollectionBrowseQuery,
) -> Result<Vec<CatalogIndexEntry>> {
    validate(query)?;
    if query
        .filters
        .library_ids
        .iter()
        .any(|id| !corpus.permits_library(LibraryId(*id)))
    {
        return Err(MediaError::NotFound("index_scope_unavailable".into()));
    }
    let f = &query.filters;
    let genres = f
        .genres
        .iter()
        .map(|v| v.trim().to_lowercase())
        .collect::<Vec<_>>();
    let kind = f.media_type.map(|v| {
        if v == MediaTypeFilter::Movie {
            "movie"
        } else {
            "series"
        }
    });
    let status = f.watch_status.as_ref().map(|v| match v {
        WatchStatusFilter::Completed => "completed",
        WatchStatusFilter::InProgress => "in_progress",
        WatchStatusFilter::Unwatched => "unwatched",
        WatchStatusFilter::RecentlyWatched { .. } => "recent",
    });
    let recent = f.watch_status.as_ref().and_then(|v| {
        if let WatchStatusFilter::RecentlyWatched { days } = v {
            Some(i64::from(*days) * 86400)
        } else {
            None
        }
    });
    let pattern = query.search.as_ref().map(|v| {
        format!(
            "%{}%",
            v.text
                .trim()
                .to_lowercase()
                .replace('\\', "\\\\")
                .replace('%', "\\%")
                .replace('_', "\\_")
        )
    });
    let search_title = query
        .search
        .as_ref()
        .is_some_and(|v| v.fields.contains(&SearchField::Title));
    let search_overview = query
        .search
        .as_ref()
        .is_some_and(|v| v.fields.contains(&SearchField::Overview));
    let primary = column(query.sort.primary)?;
    let secondary = query.sort.secondary.map(column).transpose()?;
    let descending = query.sort.order == SortOrder::Descending;
    let needs_watch = watches(query);
    let entries = sqlx::query_file_as!(
        Entry,
        "src/database/repositories/indices/catalog.sql",
        &f.library_ids,
        corpus.account_id(),
        kind,
        &genres,
        f.year_range.map(|v| i32::from(v.min)),
        f.year_range.map(|v| i32::from(v.max)),
        f.rating_range.map(|v| f64::from(v.min) / 10.0),
        f.rating_range.map(|v| f32::from(v.max) / 10.0),
        f.resolution_range.map(|v| i32::from(v.min)),
        f.resolution_range.map(|v| i32::from(v.max)),
        status,
        recent,
        pattern,
        search_title,
        search_overview,
        primary,
        secondary,
        descending,
        needs_watch
    )
    .fetch_all(connection)
    .await?;
    if entries.len() > ALL_LIBRARY_INDEX_LIMIT {
        return Err(invalid(
            "combined index exceeds 100000 matches; narrow scope",
        ));
    }
    Ok(entries
        .into_iter()
        .map(|e| CatalogIndexEntry {
            media_id: if e.kind == "movie" {
                MediaID::Movie(MovieID(e.media_id))
            } else {
                MediaID::Series(SeriesID(e.media_id))
            },
            library_id: LibraryId(e.library_id),
        })
        .collect())
}
pub fn observation(
    query: &CollectionBrowseQuery,
    corpus: &AuthorizedCorpus,
    items: &[CatalogIndexEntry],
) -> Result<BrowseCollectionObservation> {
    Ok(BrowseCollectionObservation {
        query_hash: canonical_hash(query)?,
        authority: CollectionAuthoringAuthority {
            server_id: corpus.server_id(),
            policy_revision: corpus.policy_revision(),
            corpus_revision: corpus.corpus_revision(),
        },
        ordered_membership_hash: canonical_hash(
            &items.iter().map(|v| v.media_id).collect::<Vec<_>>(),
        )?,
        member_count: items.len(),
    })
}
pub async fn all_on(
    connection: &mut PgConnection,
    corpus: &AuthorizedCorpus,
    request: AllLibraryIndicesRequest,
) -> Result<AllLibraryIndicesResponse> {
    if request.schema_version != 1 {
        return Err(MediaError::Conflict("index_upgrade_required".into()));
    }
    if request.request_id.is_nil() {
        return Err(invalid("nil index request id"));
    }
    let query = normalize(&request.filters, corpus, request.library_id)?;
    let stamp =
        prepare_on(connection, corpus, &query.filters.library_ids).await?;
    if request.expected.as_ref().is_some_and(|v| *v != stamp) {
        return Err(MediaError::Conflict("index_changed".into()));
    }
    let totals=sqlx::query_as!(Count,r#"SELECT kind,count(*) AS "total!" FROM catalog_index_entries WHERE library_id=ANY($1) GROUP BY kind"#,&query.filters.library_ids).fetch_all(&mut *connection).await?;
    let items = entries_on(connection, corpus, &query).await?;
    let mut movies = vec![];
    let mut series = vec![];
    for (position, item) in items.iter().enumerate() {
        match item.media_id {
            MediaID::Movie(_) => movies.push(position as u32),
            _ => series.push(position as u32),
        }
    }
    let counts = CatalogPartitionCounts {
        movies: CatalogPartitionCount {
            total: totals
                .iter()
                .find(|v| v.kind == "movie")
                .map_or(0, |v| v.total as usize),
            matched: movies.len(),
        },
        series: CatalogPartitionCount {
            total: totals
                .iter()
                .find(|v| v.kind == "series")
                .map_or(0, |v| v.total as usize),
            matched: series.len(),
        },
    };
    let observation = if query.filters.library_ids.is_empty() {
        None
    } else {
        Some(observation(&query, corpus, &items)?)
    };
    Ok(AllLibraryIndicesResponse {
        schema_version: 1,
        request_id: request.request_id,
        stamp,
        items,
        movies,
        series,
        counts,
        complete: true,
        normalized_query: observation.as_ref().map(|_| query),
        observation,
    })
}

pub fn validate_card_request(request: &ResolveMediaCardsRequest) -> Result<()> {
    if request.schema_version != MEDIA_CARDS_VERSION {
        return Err(MediaError::Conflict(
            "media_cards_upgrade_required".into(),
        ));
    }
    if request.request_id.is_nil()
        || request.media_ids.is_empty()
        || request.media_ids.len() > MEDIA_CARDS_LIMIT
        || request.media_ids.iter().any(|id| {
            id.as_uuid().is_nil()
                || !matches!(id, MediaID::Movie(_) | MediaID::Series(_))
        })
        || request
            .media_ids
            .iter()
            .collect::<std::collections::HashSet<_>>()
            .len()
            != request.media_ids.len()
    {
        return Err(invalid("invalid_media_card_request"));
    }
    Ok(())
}

struct CardRow {
    position: i64,
    library_id: Option<Uuid>,
    title: Option<String>,
    year: Option<i32>,
    synopsis: Option<String>,
    poster_iid: Option<Uuid>,
    backdrop_iid: Option<Uuid>,
}

pub async fn cards_on(
    connection: &mut PgConnection,
    corpus: &AuthorizedCorpus,
    request: ResolveMediaCardsRequest,
) -> Result<ResolveMediaCardsResponse> {
    validate_card_request(&request)?;
    let libraries = corpus
        .library_ids()
        .iter()
        .map(|id| id.0)
        .collect::<Vec<_>>();
    let stamp = prepare_on(connection, corpus, &libraries).await?;
    if request
        .expected
        .as_ref()
        .is_some_and(|expected| *expected != stamp)
    {
        return Err(MediaError::Conflict("media_card_index_changed".into()));
    }
    let kinds = request
        .media_ids
        .iter()
        .map(|id| {
            if matches!(id, MediaID::Movie(_)) {
                "movie".to_owned()
            } else {
                "series".to_owned()
            }
        })
        .collect::<Vec<_>>();
    let ids = request
        .media_ids
        .iter()
        .map(|id| *id.as_uuid())
        .collect::<Vec<_>>();
    let rows = sqlx::query_file_as!(
        CardRow,
        "src/database/repositories/indices/cards.sql",
        &kinds,
        &ids,
        &libraries,
        MEDIA_CARDS_SYNOPSIS_CHARACTERS as i32
    )
    .fetch_all(connection)
    .await?;
    if rows.len() != request.media_ids.len() {
        return Err(MediaError::Internal("media_card_result_shape".into()));
    }
    let mut items = Vec::with_capacity(rows.len());
    for (index, (media_id, row)) in
        request.media_ids.into_iter().zip(rows).enumerate()
    {
        if row.position != index as i64 + 1 {
            return Err(MediaError::Internal("media_card_result_order".into()));
        }
        let found = row.library_id.zip(row.title);
        let library_id = found.as_ref().map(|(id, _)| LibraryId(*id));
        let summary = found.map(|(_, title)| MediaCardSummary {
            title,
            year: row.year,
            synopsis: row.synopsis,
            poster_iid: row.poster_iid,
            backdrop_iid: row.backdrop_iid,
        });
        items.push(ResolvedMediaCard {
            media_id,
            library_id,
            summary,
        });
    }
    Ok(ResolveMediaCardsResponse {
        schema_version: MEDIA_CARDS_VERSION,
        request_id: request.request_id,
        stamp,
        items,
    })
}
