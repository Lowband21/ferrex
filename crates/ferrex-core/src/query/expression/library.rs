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
        expressions.push(pred(QueryPredicate::Between {
            field: QueryField::ReleaseYear,
            min: QueryValue::Integer(range.min.into()),
            max: QueryValue::Integer(range.max.into()),
        }));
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
        let mut fields = search.fields.clone();
        if fields.is_empty() || fields.contains(&SearchField::All) {
            fields = vec![
                SearchField::Title,
                SearchField::Overview,
                SearchField::Genre,
            ];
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
