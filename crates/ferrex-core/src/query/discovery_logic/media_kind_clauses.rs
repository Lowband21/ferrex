//! Finite literal-clause scope checks for fresh model plans only.
use super::{DiscoveryPlanLogic, credit_scope::KindRequirement};
use crate::{
    api::types::intelligence::IntelligenceMediaKind,
    query::expression::QueryValidationError,
};
use std::collections::BTreeMap;

fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|word| !word.is_empty())
        .map(str::to_lowercase)
        .collect()
}

// Film noir names a genre, rather than imposing Movie on every qualifying work.
fn normalized(words: &[String]) -> Vec<String> {
    words
        .iter()
        .enumerate()
        .map(|(index, word)| {
            if word == "film"
                && words.get(index + 1).is_some_and(|next| next == "noir")
            {
                "film".into()
            } else if matches!(
                word.as_str(),
                "movie" | "movies" | "film" | "films"
            ) {
                "@movie".into()
            } else {
                word.clone()
            }
        })
        .collect()
}

fn literal_kind(
    words: &[String],
) -> Result<Option<IntelligenceMediaKind>, QueryValidationError> {
    let movie = words.iter().enumerate().any(|(index, word)| {
        matches!(word.as_str(), "movie" | "movies" | "film" | "films")
            && !(word == "film"
                && words.get(index + 1).is_some_and(|next| next == "noir"))
    });
    let series = words.iter().any(|word| word == "series");
    if movie && series {
        return Err(QueryValidationError("Ambiguous explicit media-kind clause combines movie and series terms; split it into grounded branch-local clause mappings".into()));
    }
    Ok(if movie {
        Some(IntelligenceMediaKind::Movie)
    } else if series {
        Some(IntelligenceMediaKind::Series)
    } else {
        None
    })
}

fn insert_requirement<'a>(
    requirements: &mut BTreeMap<&'a str, KindRequirement<'a>>,
    id: &'a str,
    clause: &'a str,
    kind: IntelligenceMediaKind,
) -> Result<(), QueryValidationError> {
    if requirements.get(id).is_some_and(|old| old.kind != kind) {
        return Err(QueryValidationError(format!(
            "Mapped leaf {id:?} has conflicting explicit media-kind clauses; use distinct branch-local predicates and mappings"
        )));
    }
    requirements.insert(id, KindRequirement { kind, clause });
    Ok(())
}

impl DiscoveryPlanLogic {
    /// Validate grounded, literal Movie/Series clause scope after typed domain
    /// validation, during fresh planning only. This never changes manual AST or
    /// persisted Continue meaning and is not a general natural-language parser.
    ///
    /// A mapped kind-bearing clause must occur as a complete contiguous token
    /// fragment in the real request, with case/punctuation and standalone
    /// film/movie synonyms normalized. A kind word elsewhere is not grounding.
    /// Every literal request kind cue must be covered by such a mapping. Film
    /// noir is a genre cue. Mixed-kind, literal-OR and conflicting reused-leaf
    /// mappings reject rather than assigning scope across unrelated branches.
    ///
    /// Only effective-positive mapped references require a kind gate. Negative
    /// references still cover their request cues, but cannot force the final
    /// result kind. Negation inside a positive filter cannot prove that kind.
    /// This checks mapped literal scope, not the full meaning or polarity of
    /// arbitrary prose; independent intent review remains necessary.
    pub fn validate_explicit_media_kind_clauses(
        &self,
        prompt: &str,
        immutable_media_kinds: &[IntelligenceMediaKind],
    ) -> Result<(), QueryValidationError> {
        if self.clause_mappings.len() > 128
            || self.deterministic_filters.len() > 128
        {
            return Err(QueryValidationError(
                "Too many media-kind scope mappings".into(),
            ));
        }
        // The caller has already applied the request and clause domain bounds.
        let request_words = words(prompt);
        let request = normalized(&request_words);
        let mut covered = vec![false; request.len()];
        let mut filters = BTreeMap::new();
        let mut criteria = BTreeMap::new();
        for mapping in &self.clause_mappings {
            let clause_words = words(&mapping.clause);
            let Some(kind) = literal_kind(&clause_words)? else {
                continue;
            };
            if clause_words.iter().any(|word| word == "or") {
                return Err(QueryValidationError("Ambiguous explicit media-kind clause contains literal OR; split it into grounded branch-local clause mappings before finalizing".into()));
            }
            let fragment = normalized(&clause_words);
            let mut grounded = false;
            for (start, window) in request.windows(fragment.len()).enumerate() {
                if window == fragment {
                    grounded = true;
                    for (offset, word) in window.iter().enumerate() {
                        if matches!(word.as_str(), "@movie" | "series") {
                            covered[start + offset] = true;
                        }
                    }
                }
            }
            if !grounded {
                let clause: String = mapping.clause.chars().take(64).collect();
                return Err(QueryValidationError(format!(
                    "Explicit media-kind clause {clause:?} is not a grounded request fragment; copy the original kind-bearing clause text and preview its complete branch-local filter"
                )));
            }
            for id in &mapping.filter_ids {
                insert_requirement(&mut filters, id, &mapping.clause, kind)?;
            }
            for id in &mapping.criterion_ids {
                insert_requirement(&mut criteria, id, &mapping.clause, kind)?;
            }
        }
        for (index, word) in request.iter().enumerate() {
            if matches!(word.as_str(), "@movie" | "series") && !covered[index] {
                return Err(QueryValidationError(format!(
                    "Explicit media-kind request cue {:?} at token {} lacks a grounded clause mapping; preserve its original kind-bearing fragment and map its branch predicates before finalizing",
                    request_words[index],
                    index + 1
                )));
            }
        }
        self.validate_mapped_leaf_kinds(
            immutable_media_kinds,
            &filters,
            &criteria,
        )
    }
}

#[cfg(test)]
mod tests;
