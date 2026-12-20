//! Canonical expression execution on an already-owned connection.
use super::*;

pub async fn evaluate_on(
    connection: &mut PgConnection,
    query: &MediaQuery,
    corpus: &AuthorizedCorpus,
) -> Result<Vec<MediaWithStatus>> {
    evaluate_bounded_on(connection, query, corpus, 100_000).await
}

/// Fixture-only injection exercises the production candidate bound without
/// requiring a 100,001-row catalog to finish within the request deadline.
#[cfg(feature = "test-utils")]
pub async fn evaluate_with_test_bound_on(
    connection: &mut PgConnection,
    query: &MediaQuery,
    corpus: &AuthorizedCorpus,
    candidate_limit: usize,
) -> Result<Vec<MediaWithStatus>> {
    if candidate_limit == 0 || candidate_limit > 100_000 {
        return Err(invalid("Invalid test candidate bound"));
    }
    evaluate_bounded_on(connection, query, corpus, candidate_limit).await
}

async fn evaluate_bounded_on(
    connection: &mut PgConnection,
    query: &MediaQuery,
    corpus: &AuthorizedCorpus,
    candidate_limit: usize,
) -> Result<Vec<MediaWithStatus>> {
    let expression =
        library_expression(query).map_err(|e| invalid(e.to_string()))?;
    if query.pagination.limit > 100_000 || query.pagination.offset > 100_000 {
        return Err(invalid("Expression pagination exceeds its bounds"));
    }
    for sort in std::iter::once(query.sort.primary).chain(query.sort.secondary)
    {
        if !matches!(
            sort,
            SortBy::Title
                | SortBy::ReleaseDate
                | SortBy::Rating
                | SortBy::Runtime
                | SortBy::Resolution
                | SortBy::DateAdded
                | SortBy::CreatedAt
                | SortBy::FileSize
                | SortBy::LastWatched
                | SortBy::Popularity
        ) {
            return Err(invalid("Unsupported sort for expressive filtering"));
        }
    }
    let libraries: Vec<_> = query
        .filters
        .library_ids
        .iter()
        .copied()
        .map(LibraryId)
        .collect();
    let mut after: Option<(String, Uuid)> = None;
    let mut matches = vec![];
    let mut examined = 0;
    loop {
        let rows = authorized_window(
            &mut *connection,
            corpus,
            &libraries,
            None,
            after.as_ref().map(|v| (v.0.as_str(), v.1)),
            true,
        )
        .await?;
        if rows.is_empty() {
            break;
        }
        examined += rows.len();
        if examined > candidate_limit {
            return Err(invalid(format!(
                "Expression query exceeds {candidate_limit} authorized candidates; narrow the library scope"
            )));
        }
        let ids: Vec<_> =
            rows.iter().map(AuthorizedQueryRow::media_id).collect();
        let metadata = query_metadata_for_ids_in_connection(
            &mut *connection,
            corpus,
            &ids,
        )
        .await?;
        let last = rows.last().unwrap();
        after = Some((last.kind.clone(), last.id));
        for mut row in rows {
            if let Some((_, m)) =
                metadata.iter().find(|(id, _)| *id == row.media_id())
            {
                if expression.evaluate(m).truth == TruthValue::True {
                    // Keep only the bounded sort projection across pages.
                    // Full credits and JSON snapshots are needed only while
                    // evaluating this window, even for a 100000-work query.
                    row.payload = None;
                    let mut sort_metadata = QueryMetadata::default();
                    for field in [
                        QueryField::Title,
                        QueryField::ReleaseDate,
                        QueryField::FirstAirDate,
                        QueryField::Rating,
                        QueryField::RuntimeMinutes,
                        QueryField::Resolution,
                    ] {
                        if let Some(values) = m.fields.get(&field) {
                            sort_metadata.fields.insert(field, values.clone());
                        }
                    }
                    matches.push((row, sort_metadata));
                }
            }
        }
    }
    let extra = if std::iter::once(query.sort.primary)
        .chain(query.sort.secondary)
        .any(|s| {
            matches!(
                s,
                SortBy::FileSize | SortBy::LastWatched | SortBy::Popularity
            )
        }) {
        let ids = matches
            .iter()
            .map(|(r, _)| r.media_id())
            .collect::<Vec<_>>();
        super::sort::facts_on(connection, corpus, &ids).await?
    } else {
        std::collections::HashMap::new()
    };
    let sort_value = |row: &AuthorizedQueryRow,
                      m: &QueryMetadata,
                      sort: SortBy|
     -> Option<QueryValue> {
        if matches!(
            sort,
            SortBy::FileSize | SortBy::LastWatched | SortBy::Popularity
        ) {
            return extra
                .get(&row.media_id())
                .and_then(|facts| facts.value(sort));
        }
        if sort == SortBy::DateAdded {
            return Some(QueryValue::Integer(row.discovered));
        }
        if sort == SortBy::CreatedAt {
            return Some(QueryValue::Integer(row.created));
        }
        let field = match sort {
            SortBy::Title => QueryField::Title,
            SortBy::ReleaseDate => {
                if row.kind == "movie" {
                    QueryField::ReleaseDate
                } else {
                    QueryField::FirstAirDate
                }
            }
            SortBy::Rating => QueryField::Rating,
            SortBy::Runtime => QueryField::RuntimeMinutes,
            SortBy::Resolution => QueryField::Resolution,
            _ => return None,
        };
        m.fields.get(&field).and_then(|v| v.values.first()).cloned()
    };
    matches.sort_by(|(a, am), (b, bm)| {
        for sort in
            std::iter::once(query.sort.primary).chain(query.sort.secondary)
        {
            let av = sort_value(a, am, sort);
            let bv = sort_value(b, bm, sort);
            let comparison = match (av, bv) {
                (Some(a), Some(b)) => compare_query_values(&a, &b)
                    .unwrap_or(std::cmp::Ordering::Equal),
                (Some(_), None) => return std::cmp::Ordering::Less,
                (None, Some(_)) => return std::cmp::Ordering::Greater,
                _ => std::cmp::Ordering::Equal,
            };
            let comparison = if query.sort.order == SortOrder::Descending {
                comparison.reverse()
            } else {
                comparison
            };
            if !comparison.is_eq() {
                return comparison;
            }
        }
        (&a.kind, a.id).cmp(&(&b.kind, b.id))
    });
    let results = matches
        .into_iter()
        .skip(query.pagination.offset)
        .take(query.pagination.limit)
        .map(|(row, _)| MediaWithStatus {
            id: row.media_id(),
            watch_status: None,
        })
        .collect();
    Ok(results)
}
