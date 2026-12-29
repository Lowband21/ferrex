//! Rank openable recommendations, without treating a provider suggestion as
//! evidence of a shared credit. Reuse title discovery's bounded neighborhood.
use super::*;

/// Leave room for the two titles the player may already show near Play.
pub(super) const PREVIEW: usize = 10;

impl Selection<'_> {
    fn reason(&self, source: MediaID, feature: usize) -> Action {
        let facet = &self.graph.facets[feature];
        let fact = self.graph.fact(feature);
        let label = match facet.kind {
            FacetKind::Credit(_) => {
                let shared = match fact.label.as_str() {
                    "Cast" => "in both",
                    "Creator" | "Director" => "of both",
                    _ => "on both",
                };
                format!("{} {shared} · {}", fact.label, fact.value)
            }
            FacetKind::Motif => format!("Suggested theme · {}", fact.value),
            _ => fact.value,
        };
        let mut request = Request::new(Node::Work(source));
        request.topic = Some(facet.key.clone());
        action(label, request)
    }

    pub(super) fn related_titles(
        &self,
        source: MediaID,
        provider: &[usize],
        neighborhood: &[usize],
    ) -> Vec<RelatedTitle> {
        let mut seen = HashSet::new();
        let mut candidates = Vec::new();
        let mut supplied = 0;
        for (rank, &i) in provider.iter().chain(neighborhood).enumerate() {
            let suggested = rank < provider.len();
            // A full provider row needs no extra neighborhood scoring.
            if !suggested && supplied >= PREVIEW {
                break;
            }
            let work = &self.graph.works[i];
            if !seen.insert(i) || !self.allows(i) || work.title.is_empty() {
                continue;
            }
            let shared = self.shared(i);
            let facts = shared
                .iter()
                .copied()
                .filter(|&k| {
                    let f = &self.graph.facets[k];
                    f.subject_or_credit() && !f.broad
                })
                .take(4)
                .collect::<Vec<_>>();
            if facts.is_empty() && !suggested {
                continue;
            }
            supplied += usize::from(suggested);
            let score = self.score_shared(i, &shared);
            candidates.push((i, suggested, facts, score));
        }

        // Stable ties preserve the provider order. If several films have
        // the same director, surface another strong shared fact (such as
        // an actor) before repeating the same reason across the row.
        candidates.sort_by_key(|(_, suggested, facts, score)| {
            (facts.is_empty(), !*suggested, Reverse(*score))
        });
        let mut reasons = HashSet::new();
        let mut first = Vec::new();
        let mut rest = Vec::new();
        for (i, suggested, facts, _) in candidates {
            if let Some(&key) = facts.iter().find(|&&k| reasons.insert(k)) {
                first.push((i, suggested, Some(key)));
            } else {
                rest.push((i, suggested, facts.first().copied()));
            }
        }
        let mut room = PREVIEW.saturating_sub(supplied);
        first
            .into_iter()
            .chain(rest)
            .filter_map(|(i, suggested, why)| {
                if !suggested {
                    room = room.checked_sub(1)?;
                }
                let work = &self.graph.works[i];
                Some(RelatedTitle {
                    open: work.link.clone(),
                    title: work.title.clone(),
                    subtitle: work.subtitle(),
                    reason: why.map(|k| self.reason(source, k)),
                })
            })
            .collect()
    }
}
