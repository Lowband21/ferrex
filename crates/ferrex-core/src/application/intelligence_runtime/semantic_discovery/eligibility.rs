//! Deliberately small, deterministic grammar, never model-authored predicates.
use super::*;
use regex::Regex;
use std::sync::LazyLock;

pub(super) fn resolve(
    request: &DiscoveryRequest,
) -> Result<DiscoveryEligibility> {
    let mut result = DiscoveryEligibility {
        version: 1,
        filters: request.filters.clone(),
        recognized_clauses: Vec::new(),
    };
    // Refine carries a server-created structured prompt. Steering stays soft;
    // accepted effective filters have already been copied into its rule.
    let structured: Option<Value> = serde_json::from_str(&request.prompt).ok();
    let prompt = structured
        .as_ref()
        .and_then(|value| value.get("original_intent"))
        .and_then(Value::as_str)
        .unwrap_or(&request.prompt);
    let normalized = norm(prompt);
    let words: Vec<_> = normalized.split_whitespace().collect();
    // Do not extract fragments from negation, alternatives, reference/title
    // descriptions, quotation or preference language. Typed filters still apply.
    let guarded = prompt.chars().any(|c| {
        matches!(
            c,
            '\'' | '"' | '“' | '”' | '‘' | '’' | '/' | '?' | '(' | ')'
        )
    }) || words.iter().any(|w| {
        matches!(
            *w,
            "not"
                | "no"
                | "without"
                | "except"
                | "excluding"
                | "or"
                | "either"
                | "like"
                | "similar"
                | "unlike"
                | "about"
                | "called"
                | "titled"
                | "prefer"
                | "preferably"
                | "ideally"
                | "maybe"
                | "perhaps"
                | "if"
                | "unless"
                | "than"
                | "but"
                | "avoid"
                | "rather"
        )
    });
    if !guarded {
        let remainder =
            recognize_genres(&normalized, &mut result).or_else(|| {
                ["movies ", "films ", "series "]
                    .iter()
                    .find_map(|prefix| normalized.strip_prefix(prefix))
            });
        let region =
            remainder.unwrap_or("").split(" for ").next().unwrap_or("");
        static YEARS: LazyLock<Regex> = LazyLock::new(|| {
            Regex::new(
            r"\b(before|prior to|after|since|through|from) ([12][0-9]{3})(?: (?:to|through) ([12][0-9]{3}))?\b"
        ).unwrap()
        });
        // Only a complete date clause immediately following the requested
        // subject qualifies. A year in a plot, title or soft trailing sentence
        // must not become a release constraint.
        let leftover = YEARS.replace_all(region, " ");
        let affirmative = leftover
            .split_whitespace()
            .all(|word| matches!(word, "released" | "from" | "and"));
        for captures in YEARS.captures_iter(region).filter(|_| affirmative) {
            if captures.get(3).is_some() && &captures[1] != "from" {
                continue;
            }
            let year: i32 = captures[2].parse().expect("four-digit year");
            let (min, max) = match &captures[1] {
                "before" | "prior to" => (None, Some(year - 1)),
                "after" => (Some(year + 1), None),
                "since" => (Some(year), None),
                "through" => (None, Some(year)),
                "from" => match captures.get(3) {
                    Some(end) => {
                        (Some(year), Some(end.as_str().parse().unwrap()))
                    }
                    None => continue, // 'from 1982' may identify a reference release.
                },
                _ => unreachable!(),
            };
            if let Some(min) = min {
                result.filters.min_year = Some(
                    result.filters.min_year.map_or(min, |old| old.max(min)),
                );
            }
            if let Some(max) = max {
                result.filters.max_year = Some(
                    result.filters.max_year.map_or(max, |old| old.min(max)),
                );
            }
            result.recognized_clauses.push(captures[0].into());
        }
    }
    if result
        .filters
        .min_year
        .zip(result.filters.max_year)
        .is_some_and(|(min, max)| min > max)
    {
        return Err(invalid(
            "Explicit release-year requirements conflict with each other or the structured filters; prior results are unchanged",
        ));
    }
    let mut effective = request.clone();
    effective.filters = result.filters.clone();
    validate_discovery_request(&effective)?;
    Ok(result)
}

fn recognize_genres<'a>(
    prompt: &'a str,
    result: &mut DiscoveryEligibility,
) -> Option<&'a str> {
    let mut rest = prompt;
    loop {
        let stripped =
            ["show me ", "find ", "some ", "classic ", "early ", "older "]
                .iter()
                .find_map(|prefix| rest.strip_prefix(prefix));
        match stripped {
            Some(value) => rest = value,
            None => break,
        }
    }
    let start = rest;
    let mut required = Vec::new();
    // Longest aliases first. This recognizes a leading genre noun phrase only,
    // not a genre mentioned in a synopsis or a description of another title.
    let aliases = [
        ("science fiction", "Science Fiction"),
        ("sci fi", "Science Fiction"),
        ("animated", "Animation"),
        ("animation", "Animation"),
        ("comedies", "Comedy"),
        ("comedy", "Comedy"),
        ("dramas", "Drama"),
        ("drama", "Drama"),
        ("thrillers", "Thriller"),
        ("thriller", "Thriller"),
        ("horror", "Horror"),
        ("action", "Action"),
        ("adventure", "Adventure"),
        ("fantasy", "Fantasy"),
        ("romance", "Romance"),
        ("romantic", "Romance"),
        ("mystery", "Mystery"),
        ("documentaries", "Documentary"),
        ("documentary", "Documentary"),
        ("westerns", "Western"),
        ("western", "Western"),
    ];
    loop {
        let found = aliases.iter().find_map(|(alias, genre)| {
            if rest == *alias {
                Some(("", *genre))
            } else {
                rest.strip_prefix(alias)
                    .and_then(|s| s.strip_prefix(' '))
                    .map(|s| (s, *genre))
            }
        });
        let Some((tail, genre)) = found else { break };
        if !required.contains(&genre) {
            required.push(genre);
        }
        rest = tail;
        if let Some(tail) = rest.strip_prefix("and ") {
            rest = tail;
        }
    }
    // An unknown continuation may change the meaning ('animated effects',
    // 'comedy elements'). Leave it semantic rather than silently hardening it.
    if required.is_empty()
        || (!rest.is_empty()
            && ![
                "movies",
                "films",
                "series",
                "for ",
                "from ",
                "before ",
                "prior to ",
                "after ",
                "since ",
                "through ",
                "released ",
            ]
            .iter()
            .any(|prefix| rest == *prefix || rest.starts_with(prefix)))
    {
        return None;
    }
    let phrase = start[..start.len() - rest.len()]
        .trim()
        .trim_end_matches(" and")
        .to_owned();
    for genre in required {
        if !result
            .filters
            .genres_all
            .iter()
            .any(|g| norm(g) == norm(genre))
        {
            result.filters.genres_all.push(genre.into());
        }
    }
    result.recognized_clauses.push(phrase);
    let rest = ["movies ", "films ", "series "]
        .iter()
        .find_map(|prefix| rest.strip_prefix(prefix))
        .unwrap_or(rest);
    Some(rest)
}

#[cfg(test)]
mod tests;
