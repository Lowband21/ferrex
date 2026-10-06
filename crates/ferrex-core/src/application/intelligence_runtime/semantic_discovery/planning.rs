//! Supported filter validation and deterministic explicit-date lowering.
use super::*;
use once_cell::sync::Lazy;
use regex::Regex;

static DECADE: Lazy<Regex> = Lazy::new(|| {
    Regex::new(r"(?i)(?:\b(19\d0|20\d0)s\b|(?:^|[\s‘’'])((?:[2-9]0))s\b)")
        .unwrap()
});

/// Date arithmetic stays in code. Curly apostrophes and decade forms are equivalent.
pub fn explicit_decade(text: &str) -> Result<Option<(i32, i32)>> {
    let mut years = Vec::new();
    for captures in DECADE.captures_iter(text) {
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

pub fn validate_plan(
    mut plan: DiscoveryQueryPlan,
    request: &DiscoveryRequest,
) -> Result<DiscoveryQueryPlan> {
    if plan.version != 1
        || plan.semantic_criteria.len() > 8
        || plan.assumptions.len() > 12
        || plan.semantic_criteria.iter().any(|c| {
            c.id.is_empty()
                || c.id.len() > 64
                || c.question.trim().is_empty()
                || c.question.len() > 512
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
    // Client/authored hard constraints can only be intersected. A model cannot widen them.
    let base = &request.filters;
    let proposed = &mut plan.hard_filters;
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
    // Free text for a refinement is a JSON envelope, so use the newest steering.
    let intent: Value =
        serde_json::from_str(&request.prompt).unwrap_or(Value::Null);
    let explicit_text = intent["semantic_steering"]
        .as_array()
        .and_then(|s| s.last())
        .and_then(|s| s["instruction"].as_str())
        .unwrap_or(&request.prompt);
    if let Some((min, max)) = explicit_decade(explicit_text)? {
        if base.min_year.is_some_and(|year| year > max)
            || base.max_year.is_some_and(|year| year < min)
        {
            return Err(MediaError::Conflict(
                "Explicit decade conflicts with the retained hard year range"
                    .into(),
            ));
        }
        proposed.min_year = Some(proposed.min_year.unwrap_or(min).max(min));
        proposed.max_year = Some(proposed.max_year.unwrap_or(max).min(max));
        plan.recognized_clauses
            .push(format!("Explicit decade: {min}–{max}"));
    }
    let mut check = request.clone();
    check.filters = proposed.clone();
    validate_discovery_request(&check)?;
    Ok(plan)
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
        ] {
            assert_eq!(explicit_decade(prompt).unwrap(), Some((1980, 1989)));
        }
        assert_eq!(
            explicit_decade("practical effects before CGI").unwrap(),
            None
        );
        assert!(explicit_decade("80s and 90s").is_err());
    }
}
