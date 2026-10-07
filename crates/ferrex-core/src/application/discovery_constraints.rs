//! Deterministic discovery constraints shared by server orchestration and clients.
use crate::{
    api::types::{
        lab::{HardFilters, MediaKind},
        semantic_discovery::*,
    },
    error::{MediaError, Result},
};
use ferrex_model::MediaID;
use once_cell::sync::Lazy;
use regex::Regex;
use serde_json::Value;
use std::collections::HashSet;

pub(crate) mod eligibility;

fn invalid(message: impl Into<String>) -> MediaError {
    MediaError::InvalidMedia(message.into())
}

pub(crate) fn norm(text: &str) -> String {
    text.chars()
        .flat_map(char::to_lowercase)
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}
pub fn matches_hard_filters(
    filters: &HardFilters,
    row: &crate::api::types::lab::SnapshotRow,
) -> bool {
    let kind = if matches!(row.media_id, MediaID::Movie(_)) {
        MediaKind::Movie
    } else {
        MediaKind::Series
    };
    row.available
        && !filters.exclude_media_ids.contains(&row.media_id)
        && (filters.media_kinds.is_empty()
            || filters.media_kinds.contains(&kind))
        && (filters.genres_any.is_empty()
            || row.genres.iter().any(|g| {
                filters.genres_any.iter().any(|want| norm(want) == norm(g))
            }))
        && filters
            .genres_all
            .iter()
            .all(|want| row.genres.iter().any(|g| norm(want) == norm(g)))
        && filters
            .min_year
            .is_none_or(|min| row.year.is_some_and(|year| year >= min))
        && filters
            .max_year
            .is_none_or(|max| row.year.is_some_and(|year| year <= max))
        && filters.max_runtime_minutes.is_none_or(|max| {
            row.runtime_minutes.is_some_and(|runtime| runtime <= max)
        })
}
/// Shared request bounds for interactive and live collection acceptance.
pub fn validate_discovery_request(request: &DiscoveryRequest) -> Result<()> {
    if request.request_id.is_nil() {
        return Err(invalid(
            "Discovery requires a nonempty operation identity",
        ));
    }
    if request.prompt.trim().is_empty()
        || request.prompt.len() > 2048
        || !(1..=10_000).contains(&request.target_count)
        || request.reference_media_ids.len() > 8
        || request.pinned_media_ids.len() > request.target_count
        || request.library_ids.len() > 1024
        || request.filters.exclude_media_ids.len() > 256
        || request.filters.genres_any.len() > 16
        || request.filters.genres_all.len() > 16
        || request
            .filters
            .genres_any
            .iter()
            .chain(&request.filters.genres_all)
            .any(|genre| genre.trim().is_empty() || genre.len() > 80)
        || request
            .filters
            .min_year
            .zip(request.filters.max_year)
            .is_some_and(|(min, max)| min > max)
    {
        return Err(invalid("Discovery request exceeds its bounds"));
    }
    if !(1..=100_000).contains(&request.pipeline.max_evaluated_candidates) {
        return Err(invalid(
            "Evaluation processing limit must be 1 to 100000 candidates",
        ));
    }
    if !matches!(
        request.pipeline.planner_profile,
        DiscoveryPipelineProfile::Super | DiscoveryPipelineProfile::Luna
    ) || !matches!(
        request.pipeline.selector_profile,
        DiscoveryPipelineProfile::Super | DiscoveryPipelineProfile::Luna
    ) {
        return Err(invalid(
            "Discovery requires a supported planning and selection profile",
        ));
    }
    if request.language.as_ref().is_some_and(|language| {
        language.len() > 16
            || !language
                .chars()
                .all(|c| c.is_ascii_alphabetic() || c == '-')
    }) {
        return Err(invalid("Invalid metadata language"));
    }
    let pins: HashSet<_> = request.pinned_media_ids.iter().copied().collect();
    if pins.len() != request.pinned_media_ids.len()
        || pins.iter().any(|id| {
            request.filters.exclude_media_ids.contains(id)
                || !matches!(id, MediaID::Movie(_) | MediaID::Series(_))
        })
    {
        return Err(invalid(
            "Pinned works must be distinct, top-level and not excluded",
        ));
    }
    if request
        .reference_media_ids
        .iter()
        .any(|id| !matches!(id, MediaID::Movie(_) | MediaID::Series(_)))
    {
        return Err(invalid(
            "Reference context must name top-level movies or series",
        ));
    }
    Ok(())
}

static DECADE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)(?:\b(19\d0|20\d0)s\b|(?:^|[\s‘’'])((?:[2-9]0))s\b)")
        .unwrap()
});

/// Date arithmetic stays in code. Curly apostrophes and decade forms are equivalent.
pub fn explicit_decade(text: &str) -> Result<Option<(i32, i32)>> {
    let mut years = Vec::new();
    for captures in DECADE.captures_iter(text) {
        let span = captures.get(0).unwrap();
        let before = norm(&text[..span.start()]);
        let words: Vec<_> = before.split_whitespace().collect();
        if words.iter().rev().take(2).any(|word| {
            matches!(
                *word,
                "not"
                    | "no"
                    | "avoid"
                    | "without"
                    | "except"
                    | "excluding"
                    | "unlike"
                    | "like"
                    | "similar"
                    | "reference"
            )
        }) {
            continue;
        }
        let start = if let Some(year) = captures.get(1) {
            year.as_str()
                .parse::<i32>()
                .map_err(|_| invalid("Invalid decade"))?
        } else {
            1900 + captures[2]
                .parse::<i32>()
                .map_err(|_| invalid("Invalid decade"))?
        };
        if !years.contains(&start) {
            years.push(start);
        }
    }
    if years.len() > 1 {
        return Err(MediaError::Conflict("Multiple explicit decades require one supported year range; edit the interpretation".into()));
    }
    Ok(years.first().map(|year| (*year, *year + 9)))
}

/// Preserve the deployed affirmative numeric/genre grammar, and apply the
/// same grammar to newly accepted steering before adding the decade guard.
pub fn explicit_constraints(
    request: &DiscoveryRequest,
) -> Result<DiscoveryEligibility> {
    let mut resolved = eligibility::resolve(request)?;
    let structured: Value =
        serde_json::from_str(&request.prompt).unwrap_or(Value::Null);
    let steering = structured["semantic_steering"]
        .as_array()
        .and_then(|s| s.last())
        .and_then(|s| s["instruction"].as_str());
    if let Some(text) = steering {
        let mut newest = request.clone();
        newest.prompt = text.to_owned();
        newest.filters = resolved.filters.clone();
        let latest = eligibility::resolve(&newest)?;
        resolved.filters = latest.filters;
        resolved
            .recognized_clauses
            .extend(latest.recognized_clauses);
    }
    if let Some((min, max)) =
        explicit_decade(steering.unwrap_or(&request.prompt))?
    {
        resolved.filters.min_year =
            Some(resolved.filters.min_year.unwrap_or(min).max(min));
        resolved.filters.max_year =
            Some(resolved.filters.max_year.unwrap_or(max).min(max));
        resolved
            .recognized_clauses
            .push(format!("Explicit decade: {min}–{max}"));
    }
    if resolved
        .filters
        .min_year
        .zip(resolved.filters.max_year)
        .is_some_and(|(min, max)| min > max)
    {
        return Err(MediaError::Conflict("Explicit release-year requirements conflict with the retained hard constraints".into()));
    }
    Ok(resolved)
}

pub fn validate_plan(
    mut plan: DiscoveryQueryPlan,
    request: &DiscoveryRequest,
) -> Result<DiscoveryQueryPlan> {
    if plan.version == 1 && plan.semantic_criteria.is_empty() {
        return Err(invalid(
            "Planner omitted semantic criteria; the original semantic intent has not been evaluated. Prior results are unchanged",
        ));
    }
    if !matches!(plan.version, 1 | 2)
        || plan.semantic_criteria.len() > 8
        || plan.assumptions.len() > 12
        || plan.semantic_criteria.iter().any(|c| {
            c.id.is_empty()
                || c.id.len() > 64
                || c.question.trim().is_empty()
                || c.question.len() > 512
                || c.scope.len() > 1024
                || c.positive_criteria.len() > 16
                || c.negative_criteria.len() > 16
                || c.required_fields.len() > 32
                || c.positive_criteria
                    .iter()
                    .chain(&c.negative_criteria)
                    .any(|v| v.trim().is_empty() || v.len() > 512)
        })
        || plan.assumptions.iter().any(|a| {
            a.id.is_empty()
                || a.id.len() > 64
                || a.interpretation.trim().is_empty()
                || a.interpretation.len() > 1024
        })
    {
        return Err(invalid(
            "Unsupported query plan or overlong semantic criteria",
        ));
    }
    let mut ids = HashSet::new();
    if plan.semantic_criteria.iter().any(|c| !ids.insert(&c.id)) {
        return Err(invalid("Query criteria must have distinct identities"));
    }
    if !plan.conflicts.is_empty() {
        return Err(MediaError::Conflict(format!(
            "Interpretation conflicts: {}",
            plan.conflicts.join("; ")
        )));
    }
    if plan.version == 2 {
        if plan.semantic_criteria.iter().any(|criterion| {
            criterion.scope.trim().is_empty()
                || criterion.positive_criteria.is_empty()
        }) {
            return Err(invalid(
                "Version 2 criteria require explicit scope and positive criteria",
            ));
        }
        let logic = plan.logic.as_ref().ok_or_else(|| {
            invalid("Version 2 requires complete Boolean logic")
        })?;
        logic
            .validate(&plan.semantic_criteria)
            .map_err(|error| invalid(error.to_string()))?;
        // Structured user filters are globally authoritative. Natural-language
        // predicates live exclusively in their typed branches; flattening an
        // era or a person out of an OR would change the query's meaning.
        plan.explicit_filters = request.filters.clone();
        plan.hard_filters = request.filters.clone();
        plan.hard_filters.available_only = true;
        validate_discovery_request(request)?;
        return Ok(plan);
    }
    if plan.logic.is_some() {
        return Err(invalid("Version 1 cannot carry version 2 logic"));
    }
    // The planner may author actual supported filters, but cannot promote a
    // working interpretation into immutable user constraints. Typed filters
    // and the code-recognized affirmative decade are the provenance authority.
    let constraints = explicit_constraints(request)?;
    let explicit = constraints.filters;
    plan.recognized_clauses
        .extend(constraints.recognized_clauses);
    plan.explicit_filters = explicit.clone();
    intersect_filters(&explicit, &mut plan.hard_filters)?;
    let mut check = request.clone();
    check.filters = plan.hard_filters.clone();
    validate_discovery_request(&check)?;
    Ok(plan)
}

fn intersect_filters(
    base: &HardFilters,
    proposed: &mut HardFilters,
) -> Result<()> {
    if !base.media_kinds.is_empty() {
        if proposed.media_kinds.is_empty() {
            proposed.media_kinds = base.media_kinds.clone();
        } else {
            proposed
                .media_kinds
                .retain(|kind| base.media_kinds.contains(kind));
            if proposed.media_kinds.is_empty() {
                return Err(MediaError::Conflict("Planned media kind conflicts with the retained hard filter".into()));
            }
        }
    }
    for genre in &base.genres_all {
        if !proposed.genres_all.contains(genre) {
            proposed.genres_all.push(genre.clone());
        }
    }
    // Two independent OR clauses cannot be represented by a single widened OR.
    if !base.genres_any.is_empty() {
        if proposed.genres_any.is_empty() {
            proposed.genres_any = base.genres_any.clone();
        } else if !base
            .genres_any
            .iter()
            .all(|g| proposed.genres_any.iter().any(|p| norm(g) == norm(p)))
        {
            return Err(MediaError::Conflict("Planned genre clause conflicts with the retained any-genre filter".into()));
        } else {
            proposed.genres_any = base.genres_any.clone();
        }
    }
    proposed.min_year = match (base.min_year, proposed.min_year) {
        (Some(a), Some(b)) => Some(a.max(b)),
        (a, b) => a.or(b),
    };
    proposed.max_year = match (base.max_year, proposed.max_year) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    };
    proposed.max_runtime_minutes =
        match (base.max_runtime_minutes, proposed.max_runtime_minutes) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
    for id in &base.exclude_media_ids {
        if !proposed.exclude_media_ids.contains(id) {
            proposed.exclude_media_ids.push(*id);
        }
    }
    proposed.available_only = true;
    if proposed
        .min_year
        .zip(proposed.max_year)
        .is_some_and(|(min, max)| min > max)
    {
        return Err(MediaError::Conflict(
            "Planned hard-year bounds conflict with explicit constraints"
                .into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn explicit_decades_are_code_ranges_and_multiple_ranges_conflict() {
        for prompt in [
            "classic ’80s sci-fi from before CGI",
            "classic '80s sci-fi",
            "80s science fiction",
            "1980s science fiction",
            "80s sci-fi without CGI",
            "80s sci-fi, not horror",
        ] {
            assert_eq!(explicit_decade(prompt).unwrap(), Some((1980, 1989)));
        }
        assert_eq!(
            explicit_decade("practical effects before CGI").unwrap(),
            None
        );
        assert!(explicit_decade("80s and 90s").is_err());
        for prompt in [
            "no 80s sci-fi",
            "avoid 80s films",
            "not 80s films",
            "like 80s films",
        ] {
            assert_eq!(explicit_decade(prompt).unwrap(), None);
        }
    }
}
