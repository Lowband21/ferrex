//! Keep the selected link, facts common to the displayed set, and
//! additional links to one particular title separate. Compare indexed
//! identities here, never display names or punctuation on the client.
use super::*;

impl Catalog {
    pub(super) fn fact(&self, k: usize) -> Fact {
        let f = &self.facets[k];
        let label = match f.kind {
            FacetKind::Credit(person) => {
                // The key is constructed as person:<provider id>:<job>.
                // Preserve the full job and the independent display name.
                return Fact {
                    label: f
                        .key
                        .splitn(3, ':')
                        .nth(2)
                        .unwrap_or("Credit")
                        .into(),
                    value: self.people[&person].name.clone(),
                };
            }
            FacetKind::Topic => "Subject",
            FacetKind::Motif => "Suggested theme",
            FacetKind::Genre => "Genre",
            FacetKind::Period => "Decade",
        };
        Fact {
            label: label.into(),
            value: f.label.clone(),
        }
    }
}

impl Pattern {
    pub(in super::super) fn explain(
        self,
        graph: &Catalog,
        scope: String,
    ) -> Evidence {
        let facts = std::iter::once(self.first)
            .chain(self.second)
            .map(|k| graph.fact(k))
            .collect();
        Evidence { scope, facts }
    }
}

impl Explore<'_> {
    /// A saved connection can be opened from an unrelated title. Keeping
    /// one side of a two-pick suggestion can also leave the other behind.
    fn anchor(&self, pattern: Pattern) -> Option<String> {
        let matching = |node| match node {
            Node::Work(id) => {
                let work = &self.catalog.works[self.catalog.ids[&id]];
                pattern.includes(work).then(|| self.pick_title(work))
            }
            _ => None,
        };
        match (
            matching(self.request.source),
            self.request.other.and_then(matching),
        ) {
            (Some(_), Some(_)) => Some("both picks".into()),
            (a, b) => a.or(b),
        }
    }

    pub(super) fn explain_matches(
        &self,
        s: &Selection<'_>,
        pattern: Pattern,
        group: &mut Group,
    ) {
        let graph = self.catalog;
        let matches: Vec<_> = group
            .items
            .iter()
            .filter_map(|c| c.open.as_ref().map(|l| graph.ids[&l.media_id]))
            .collect();
        let n = matches.len();
        if n == 0 || n != group.items.len() {
            return;
        }
        let shelf = matches!(self.request.source, Node::Collection(_));
        let anchor = self.anchor(pattern);
        let scope = match (anchor.as_deref(), n) {
            (Some(title), 1) => format!("Shared with {title}"),
            (Some(title), 2) => format!("Shared by {title} and both matches"),
            (Some(title), _) => {
                format!("Shared by {title} and all {n} matches here")
            }
            (None, _) if shelf && self.request.topic.is_none() => {
                "Shared with titles in this collection".into()
            }
            (None, 1) => "In this match".into(),
            (None, 2) => "In both matches".into(),
            (None, _) => format!("In all {n} matches here"),
        };
        group.shared.push(pattern.explain(graph, scope));

        // Do this after filtering and pagination, using the same visible
        // slice the client draws. Use a set for membership and the ranked
        // order for display. Do not repeat a weaker common credit under
        // two separate cards just because the heading already has two.
        let mut common = HashSet::new();
        if n > 1 {
            let mut shown = 0;
            for k in s.shared(matches[0]) {
                if pattern.contains(k)
                    || !matches[1..].iter().all(|&i| {
                        graph.works[i].features.binary_search(&k).is_ok()
                    })
                {
                    continue;
                }
                common.insert(k);
                if shown >= 2 || !graph.facets[k].subject_or_credit() {
                    continue;
                }
                // Following a saved link, or keeping one side of a bridge,
                // can change which seed is responsible for this extra fact.
                let scope = if shelf {
                    "Also in this collection and every match here".into()
                } else if anchor.is_some() && self.request.other.is_none() {
                    "Also shared by all".into()
                } else if let Some(title) = self.anchor(Pattern::single(k)) {
                    format!("Also in {title} and every match here")
                } else {
                    continue;
                };
                add_fact(&mut group.shared, scope, graph.fact(k));
                shown += 1;
            }
        }
        for (card, i) in group.items.iter_mut().zip(matches) {
            // Keep the original highest ranked lines on the wire for older
            // clients. New players use the heading plus any card blocks.
            let links = s.shared(i);
            let other = links.iter().copied().filter(|&k| !pattern.contains(k));
            for k in other.clone().take(2) {
                let f = &graph.facets[k];
                card.reasons.push(if f.kind == FacetKind::Motif {
                    format!("Possible theme · {}", f.label)
                } else {
                    f.label.clone()
                });
            }
            for k in other.filter(|k| !common.contains(k)).take(2) {
                let scope = if shelf {
                    "Also shared with titles in this collection".into()
                } else if let Some(title) = self.anchor(Pattern::single(k)) {
                    format!("Also with {title}")
                } else {
                    continue;
                };
                add_fact(&mut card.evidence, scope, graph.fact(k));
            }
        }
    }
}

fn add_fact(blocks: &mut Vec<Evidence>, scope: String, fact: Fact) {
    if let Some(block) = blocks.iter_mut().find(|b| b.scope == scope) {
        block.facts.push(fact);
    } else {
        blocks.push(Evidence {
            scope,
            facts: vec![fact],
        });
    }
}
