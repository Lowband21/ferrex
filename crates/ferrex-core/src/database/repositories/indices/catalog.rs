//! Connection-owned scalar index execution shared by All Browse and Save.
mod sort_groups;

use crate::{
    api::types::{
        FilterIndicesRequest, catalog_indices::*, collection_authoring::*,
        media_cards::*,
    },
    application::lab_selection::{canonical_hash, canonical_hash_media_ids},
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
        home_row_windows_v1: true,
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
            "content_ratings_any",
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
    if crate::api::types::filters::canonical_content_ratings(&f.content_ratings)
        .is_none()
        || f.genres.len() > 100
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
            content_ratings:
                crate::api::types::filters::canonical_content_ratings(
                    &spec.content_ratings,
                )
                .ok_or_else(|| invalid("invalid parental rating"))?,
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
    let sequence = prepare_catalog_on(connection, corpus, scope).await?;
    prepare_watch_on(connection, corpus, sequence).await
}

pub(super) async fn prepare_catalog_on(
    connection: &mut PgConnection,
    corpus: &AuthorizedCorpus,
    scope: &[Uuid],
) -> Result<i64> {
    if scope
        .iter()
        .any(|id| !corpus.permits_library(LibraryId(*id)))
    {
        return Err(MediaError::NotFound("index_scope_unavailable".into()));
    }
    Ok(sqlx::query_scalar!(
        r#"SELECT catalog_index_prepare($1) AS "sequence!""#,
        scope
    )
    .fetch_one(&mut *connection)
    .await
    .map_err(|error| match &error {
        sqlx::Error::Database(db)
            if db.code().as_deref() == Some("P0001")
                && db.message() == CATALOG_INDEX_PREPARING =>
        {
            MediaError::Conflict(CATALOG_INDEX_PREPARING.into())
        }
        _ => MediaError::Database(error),
    })?)
}

pub(super) async fn prepare_watch_on(
    connection: &mut PgConnection,
    corpus: &AuthorizedCorpus,
    catalog_sequence: i64,
) -> Result<AllLibraryIndexStamp> {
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
    sort_value: Option<i64>,
    kind: String,
    media_id: Uuid,
    library_id: Uuid,
}
impl Entry {
    fn item(self) -> CatalogIndexEntry {
        CatalogIndexEntry {
            media_id: if self.kind == "movie" {
                MediaID::Movie(MovieID(self.media_id))
            } else {
                MediaID::Series(SeriesID(self.media_id))
            },
            library_id: LibraryId(self.library_id),
        }
    }
}

struct Count {
    kind: String,
    total: i64,
}
/// True when no filter or search can drop a ready entry of the scope. Sorting
/// only reorders rows (the watch join is a LEFT JOIN), and a present-but-blank
/// search still constrains matches, so `search` must be absent.
fn matches_whole_scope(query: &CollectionBrowseQuery) -> bool {
    let f = &query.filters;
    f.media_type.is_none()
        && f.genres.is_empty()
        && f.content_ratings.is_empty()
        && f.year_range.is_none()
        && f.rating_range.is_none()
        && f.resolution_range.is_none()
        && f.watch_status.is_none()
        && query.search.is_none()
}
fn scope_total(
    totals: &Option<Vec<Count>>,
    kind: &str,
    matched: usize,
) -> usize {
    totals.as_ref().map_or(matched, |totals| {
        totals
            .iter()
            .find(|v| v.kind == kind)
            .map_or(0, |v| v.total as usize)
    })
}
pub async fn entries_on(
    connection: &mut PgConnection,
    corpus: &AuthorizedCorpus,
    query: &CollectionBrowseQuery,
) -> Result<Vec<CatalogIndexEntry>> {
    Ok(rows_on(connection, corpus, query)
        .await?
        .into_iter()
        .map(Entry::item)
        .collect())
}

async fn rows_on(
    connection: &mut PgConnection,
    corpus: &AuthorizedCorpus,
    query: &CollectionBrowseQuery,
) -> Result<Vec<Entry>> {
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
    let content_ratings =
        crate::api::types::filters::canonical_content_ratings(
            &f.content_ratings,
        )
        .ok_or_else(|| invalid("invalid parental rating"))?;
    let labels = crate::api::types::filters::PARENTAL_RATINGS
        .iter()
        .map(|label| label.to_string())
        .collect::<Vec<_>>();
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
        needs_watch,
        &content_ratings,
        &labels
    )
    .fetch_all(connection)
    .await?;
    if entries.len() > ALL_LIBRARY_INDEX_LIMIT {
        return Err(invalid(
            "combined index exceeds 100000 matches; narrow scope",
        ));
    }
    Ok(entries)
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
        ordered_membership_hash: canonical_hash_media_ids(
            &items.iter().map(|v| v.media_id).collect::<Vec<_>>(),
        )?,
        member_count: items.len(),
    })
}
pub(super) fn normalize_all_request(
    corpus: &AuthorizedCorpus,
    request: &AllLibraryIndicesRequest,
) -> Result<CollectionBrowseQuery> {
    if request.schema_version != 1 {
        return Err(MediaError::Conflict("index_upgrade_required".into()));
    }
    if request.request_id.is_nil() {
        return Err(invalid("nil index request id"));
    }
    normalize(&request.filters, corpus, request.library_id)
}

/// Continue on the transaction that admitted this exact scope and stamp.
pub(super) async fn all_prepared_on(
    connection: &mut PgConnection,
    corpus: &AuthorizedCorpus,
    request: AllLibraryIndicesRequest,
    query: CollectionBrowseQuery,
    stamp: AllLibraryIndexStamp,
) -> Result<AllLibraryIndicesResponse> {
    if request.expected.as_ref().is_some_and(|v| *v != stamp) {
        return Err(MediaError::Conflict("index_changed".into()));
    }
    // An unrestricted query matches every ready entry of its scope, so the
    // per-kind scope totals are the matched counts and need no second scan.
    let totals = if matches_whole_scope(&query) {
        None
    } else {
        Some(sqlx::query_as!(Count,r#"SELECT kind,count(*) AS "total!" FROM catalog_index_entries e JOIN catalog_index_ready r ON r.library_id=e.library_id AND r.storage_generation=e.generation WHERE e.library_id=ANY($1) GROUP BY kind"#,&query.filters.library_ids).fetch_all(&mut *connection).await?)
    };
    let rows = rows_on(connection, corpus, &query).await?;
    let sort_groups = sort_groups::runs(
        query.sort.primary,
        rows.iter().map(|e| e.sort_value),
    );
    // Keep the title index as small as before. For other sorts send one
    // scalar per position from the same authorized read. A day is sufficient
    // for a caption, including for the account's watch history.
    let sort_values = match query.sort.primary {
        SortBy::Title => Vec::new(),
        SortBy::DateAdded
        | SortBy::CreatedAt
        | SortBy::ReleaseDate
        | SortBy::LastWatched => rows
            .iter()
            .map(|row| row.sort_value.map(|ms| ms.div_euclid(86_400_000)))
            .collect(),
        _ => rows.iter().map(|row| row.sort_value).collect(),
    };
    let items: Vec<_> = rows.into_iter().map(Entry::item).collect();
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
            total: scope_total(&totals, "movie", movies.len()),
            matched: movies.len(),
        },
        series: CatalogPartitionCount {
            total: scope_total(&totals, "series", series.len()),
            matched: series.len(),
        },
    };
    let observation = if query.filters.library_ids.is_empty() {
        None
    } else {
        Some(observation(&query, corpus, &items)?)
    };
    Ok(AllLibraryIndicesResponse {
        sort_groups,
        sort_values,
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

/// The index admission already holds the catalog, access and watch fences.
/// Project one short prefix under the same fences. The caller verifies the
/// stamp after encoding both parts and commits before disclosing the bytes.
pub(super) async fn index_page(
    connection: &mut PgConnection,
    libraries: &[Uuid],
    index: AllLibraryIndicesResponse,
    first_cards: usize,
) -> Result<Vec<u8>> {
    use crate::api::ApiResponse;
    if (1..=MEDIA_CARDS_LIMIT).contains(&first_cards) && !index.items.is_empty()
    {
        // The player presents movies first, then series. The mixed item
        // array alone is not the display order for combined libraries.
        let media_ids = index
            .movies
            .iter()
            .chain(&index.series)
            .take(first_cards)
            .map(|&i| index.items[i as usize].media_id)
            .collect();
        let request = ResolveMediaCardsRequest {
            schema_version: MEDIA_CARDS_VERSION,
            request_id: index.request_id,
            media_ids,
            expected: Some(index.stamp.clone()),
        };
        // Repeated identities across libraries are valid in an index, but
        // not in a card request. Preserve the standalone index in that case.
        if validate_card_request(&request).is_err() {
            return Ok(serde_json::to_vec(&ApiResponse::success(index))?);
        }
        let cards = cards_prepared_on(
            connection,
            request,
            libraries,
            index.stamp.clone(),
        )
        .await?;
        // A very long title must not make the index undisplayable or
        // circumvent the separate summary response's byte budget.
        if encode_card_envelope(&cards).is_ok() {
            return Ok(serde_json::to_vec(&ApiResponse::success(
                BrowsePageV1 {
                    index,
                    first_cards: cards,
                },
            ))?);
        }
    }
    Ok(serde_json::to_vec(&ApiResponse::success(index))?)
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
    theme_color: Option<String>,
    available_seasons: Option<i32>,
    number_of_seasons: Option<i32>,
    runtime: Option<i64>,
    rating: Option<f64>,
    content_rating: Option<String>,
    resolution: Option<i32>,
    bitrate: Option<i64>,
    file_size: Option<i64>,
    genres: Vec<String>,
}

pub(super) async fn cards_prepared_on(
    connection: &mut PgConnection,
    request: ResolveMediaCardsRequest,
    libraries: &[Uuid],
    stamp: AllLibraryIndexStamp,
) -> Result<ResolveMediaCardsResponse> {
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
        libraries,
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
            theme_color: row.theme_color,
            available_seasons: row
                .available_seasons
                .and_then(|n| n.try_into().ok()),
            number_of_seasons: row
                .number_of_seasons
                .and_then(|n| n.try_into().ok()),
            facts: MediaCardFacts {
                runtime_minutes: row.runtime.and_then(|v| v.try_into().ok()),
                rating_tenths: row
                    .rating
                    .filter(|v| (0.0..=10.0).contains(v))
                    .map(|v| (v * 10.0).round() as u8),
                content_rating: row.content_rating,
                resolution: row.resolution.and_then(|v| v.try_into().ok()),
                bitrate: row.bitrate.and_then(|v| v.try_into().ok()),
                file_size: row.file_size.and_then(|v| v.try_into().ok()),
                genres: row.genres,
            },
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

/// Same account/grant -> catalog -> watch lock order as atomic indexed Save.
/// Compare the complete permitted scope before serving the middleware corpus.
pub async fn lock_authority_on(
    connection: &mut PgConnection,
    corpus: &AuthorizedCorpus,
) -> Result<()> {
    let fresh =
        crate::database::repositories::collections::channel_source::corpus_on(
            connection,
            corpus.account_id(),
        )
        .await?;
    if fresh.server_id() != corpus.server_id()
        || fresh.policy_revision() != corpus.policy_revision()
        || fresh.corpus_revision() != corpus.corpus_revision()
        || fresh.library_ids() != corpus.library_ids()
    {
        return Err(MediaError::Conflict("catalog_authority_changed".into()));
    }
    Ok(())
}

/// Final verification on the same connection that holds the response fence,
/// after its JSON envelope is prepared and immediately before committing it.
pub async fn verify_stamp_on(
    connection: &mut PgConnection,
    corpus: &AuthorizedCorpus,
    stamp: &AllLibraryIndexStamp,
) -> Result<()> {
    let current = sqlx::query_scalar!(
        r#"SELECT true AS "current!"
        FROM account_content_policies p JOIN users u ON u.id=p.account_id
        CROSS JOIN content_access_server s CROSS JOIN catalog_index_state c
        JOIN catalog_index_watch_sequence w ON w.account_id=p.account_id
        WHERE p.account_id=$1 AND u.is_active AND p.revision=$2
            AND s.server_id=$3 AND s.corpus_revision=$4
            AND c.sequence=$5 AND w.sequence=$6
        FOR SHARE OF p,u,s,c,w"#,
        stamp.account_id,
        stamp.policy_revision,
        stamp.server_id,
        stamp.corpus_revision,
        stamp.catalog_sequence,
        stamp.watch_sequence
    )
    .fetch_optional(connection)
    .await?
    .unwrap_or(false);
    if !current
        || stamp.account_id != corpus.account_id()
        || stamp.server_id != corpus.server_id()
        || stamp.policy_revision != corpus.policy_revision()
        || stamp.corpus_revision != corpus.corpus_revision()
    {
        return Err(MediaError::Conflict("catalog_index_changed".into()));
    }
    Ok(())
}

pub fn encode_cards(response: ResolveMediaCardsResponse) -> Result<Vec<u8>> {
    encode_card_envelope(&response)
}

fn encode_card_envelope(
    response: &ResolveMediaCardsResponse,
) -> Result<Vec<u8>> {
    let mut writer = CardEnvelopeWriter {
        bytes: Vec::new(),
        too_large: false,
    };
    let result = serde_json::to_writer(
        &mut writer,
        &crate::api::ApiResponse::success(response),
    );
    if writer.too_large {
        return Err(invalid(
            "media_card_response_too_large; request fewer identities",
        ));
    }
    result?;
    Ok(writer.bytes)
}
struct CardEnvelopeWriter {
    bytes: Vec<u8>,
    too_large: bool,
}
impl std::io::Write for CardEnvelopeWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        if bytes.len()
            > MEDIA_CARDS_MAX_RESPONSE_BYTES.saturating_sub(self.bytes.len())
        {
            self.too_large = true;
            return Err(std::io::Error::other("media card envelope limit"));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}
