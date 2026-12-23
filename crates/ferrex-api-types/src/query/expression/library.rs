use super::*;
use crate::domain::watch::WatchStatusFilter;
use crate::query::types::{MediaQuery, MediaTypeFilter, SearchField};
/// Compile existing library controls into the same expression evaluator. The
/// account/library capability is applied in the repository before this function.
pub fn library_expression(
    query: &MediaQuery,
) -> Result<QueryExpression, QueryValidationError> {
    let mut expressions = Vec::new();
    let pred = |predicate| QueryExpression::Predicate { predicate };
    if let Some(e) = &query.expression {
        e.validate()?;
        expressions.push(e.clone());
    }
    if let Some(kind) = query.filters.media_type {
        let kind = match kind {
            MediaTypeFilter::Movie => "movie",
            MediaTypeFilter::Series => "series",
            MediaTypeFilter::Episode => "episode",
            MediaTypeFilter::Season => {
                return Err(invalid(
                    "Expressive season filtering is unsupported; filter series or episodes",
                ));
            }
        };
        expressions.push(pred(QueryPredicate::Equal {
            field: QueryField::MediaKind,
            value: QueryValue::Text(kind.into()),
        }));
    }
    if !query.filters.content_ratings.is_empty() {
        return Err(invalid(
            "Primary parental ratings require a catalog index query",
        ));
    }
    if !query.filters.genres.is_empty() {
        expressions.push(pred(QueryPredicate::In {
            field: QueryField::Genre,
            values: query
                .filters
                .genres
                .iter()
                .cloned()
                .map(QueryValue::Text)
                .collect(),
        }));
    }
    if let Some(range) = query.filters.year_range {
        expressions
            .push(era_expression(i32::from(range.min), i32::from(range.max)));
    }
    if let Some(range) = query.filters.resolution_range {
        expressions.push(pred(QueryPredicate::Between {
            field: QueryField::Resolution,
            min: QueryValue::Integer(range.min.into()),
            max: QueryValue::Integer(range.max.into()),
        }));
    }
    if let Some(range) = query.filters.rating_range {
        let scale = 10f64.powi(crate::api::types::RATING_DECIMAL_SCALE as i32);
        expressions.push(pred(QueryPredicate::Between {
            field: QueryField::Rating,
            min: QueryValue::Number(f64::from(range.min) / scale),
            max: QueryValue::Number(f64::from(range.max) / scale),
        }));
    }
    if let Some(watch) = &query.filters.watch_status {
        let value = match watch {
            WatchStatusFilter::Unwatched => "unwatched",
            WatchStatusFilter::InProgress => "in_progress",
            WatchStatusFilter::Completed => "completed",
            WatchStatusFilter::RecentlyWatched { .. } => {
                return Err(invalid(
                    "Recently watched time windows are unsupported with expressive filtering",
                ));
            }
        };
        expressions.push(pred(QueryPredicate::Equal {
            field: QueryField::WatchStatus,
            value: QueryValue::Text(value.into()),
        }));
    }
    if let Some(search) = &query.search {
        if search.fuzzy {
            return Err(invalid(
                "Expressive filtering supports exact text search; disable fuzzy search",
            ));
        }
        let fields = search.fields.clone();
        if fields.is_empty() || fields.contains(&SearchField::All) {
            return Err(invalid(
                "Specify title, overview or genre text fields; person filters require resolved credit identities",
            ));
        }
        let mut search_expressions = vec![];
        for field in fields {
            search_expressions.push(pred(match field{
            SearchField::Title=>QueryPredicate::Contains{field:QueryField::Title,text:search.text.clone()},
            SearchField::Overview=>QueryPredicate::Contains{field:QueryField::Description,text:search.text.clone()},
            SearchField::Genre=>QueryPredicate::Equal{field:QueryField::Genre,value:QueryValue::Text(search.text.clone())},
            _=>return Err(invalid("Cast and crew filters require resolved person identities in a credit expression")),
        }));
        }
        expressions.push(QueryExpression::Any {
            expressions: search_expressions,
        });
    }
    if expressions.is_empty() {
        expressions.push(pred(QueryPredicate::In {
            field: QueryField::MediaKind,
            values: vec![
                QueryValue::Text("movie".into()),
                QueryValue::Text("series".into()),
                QueryValue::Text("episode".into()),
            ],
        }));
    }
    let result = QueryExpression::All { expressions };
    result.validate()?;
    Ok(result)
}

/// Adapt the existing Apply/Clear payload without maintaining a second filter
/// grammar. The library kind is server-resolved, never inferred from the user.
pub fn filter_indices_query(
    spec: &crate::api::types::FilterIndicesRequest,
    library_id: ferrex_model::LibraryId,
    kind: MediaTypeFilter,
) -> Result<MediaQuery, QueryValidationError> {
    use crate::query::types::*;
    if spec.media_type.is_some_and(|requested| requested != kind) {
        return Err(invalid(
            "Requested media type does not match this library",
        ));
    }
    let mut query = MediaQuery {
        filters: MediaFilters {
            media_type: Some(kind),
            watch_status: spec.watch_status.clone(),
            content_ratings: spec.content_ratings.clone(),
            genres: spec.genres.clone(),
            year_range: spec.year_range,
            rating_range: spec.rating_range,
            resolution_range: spec.resolution_range,
            library_ids: vec![library_id.0],
        },
        sort: SortCriteria {
            primary: spec.sort.unwrap_or(SortBy::Title),
            order: spec.order.unwrap_or(SortOrder::Ascending),
            secondary: None,
        },
        search: spec.search.as_ref().filter(|s| !s.trim().is_empty()).map(
            |text| SearchQuery {
                text: text.trim().into(),
                fields: vec![SearchField::Title, SearchField::Overview],
                fuzzy: false,
            },
        ),
        pagination: Pagination {
            offset: 0,
            limit: 100_000,
        },
        ..Default::default()
    };
    let expression = library_expression(&query)?;
    query.expression = Some(expression);
    query.filters = MediaFilters {
        library_ids: vec![library_id.0],
        ..Default::default()
    };
    query.search = None;
    Ok(query)
}
