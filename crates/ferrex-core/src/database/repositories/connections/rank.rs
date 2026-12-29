//! Local, overlapping neighborhoods. Counts and scores depend only on the
//! eligible catalog. Interpretation is kept out of the exact credit graph.

use super::*;
use std::cmp::Reverse;

mod evidence;
mod patterns;
mod related;
use patterns::Pattern;

pub(super) struct Selection<'a> {
    graph: &'a Catalog,
    viewer: &'a Viewer,
    filters: &'a Filters,
    seeds: HashSet<usize>,
    omitted: HashSet<usize>,
    features: HashSet<usize>,
    directors: HashSet<i64>,
    genres: HashSet<usize>,
    franchises: HashSet<&'a str>,
    without: Option<Pattern>,
    known_directors: bool,
    known_genres: bool,
}

fn directors(w: &Work) -> impl Iterator<Item = i64> + '_ {
    w.credits
        .iter()
        .filter(|c| c.job == "Director")
        .map(|c| c.person)
}

impl Selection<'_> {
    pub(super) fn has_franchises(&self) -> bool {
        !self.franchises.is_empty()
    }
    pub(super) fn filter_limitation(&self) -> Option<&'static str> {
        if self.filters.other_directors && !self.known_directors {
            Some(
                "At least one starting title lacks a director credit. Allow shared directors to see more suggestions.",
            )
        } else if self.filters.outside_genres && !self.known_genres {
            Some(
                "At least one starting title lacks genre information. Allow shared genres to see more suggestions.",
            )
        } else {
            None
        }
    }

    fn examples(&self, pattern: Pattern) -> String {
        // Only the selected collection's visible members can explain the
        // observation. Postings have the same stable order as the catalog.
        pattern
            .members(self.graph)
            .filter(|i| self.seeds.contains(i))
            .take(2)
            .map(|i| self.graph.works[i].title.as_str())
            .collect::<Vec<_>>()
            .join(" and ")
    }

    fn allows(&self, i: usize) -> bool {
        let w = &self.graph.works[i];
        let f = self.filters;
        if w.episode()
            || self.seeds.contains(&i)
            || self.omitted.contains(&i)
            || f.hide_watched
                && w.editions.iter().any(|id| self.viewer.watched.contains(id))
            || f.max_minutes.is_some_and(|max| {
                w.series() || w.minutes.is_none_or(|m| m > max)
            })
        {
            return false;
        }
        if self.without.is_some_and(|pattern| pattern.includes(w))
            || f.other_franchises
                && w.franchise
                    .as_deref()
                    .is_some_and(|key| self.franchises.contains(key))
        {
            return false;
        }
        if f.outside_genres
            && (!self.known_genres
                || !w
                    .features
                    .iter()
                    .any(|&k| self.graph.facets[k].kind == FacetKind::Genre)
                || w.features.iter().any(|k| self.genres.contains(k)))
        {
            return false;
        }
        if f.other_directors
            && (!self.known_directors
                || directors(w).next().is_none()
                || directors(w).any(|p| self.directors.contains(&p)))
        {
            return false;
        }
        true
    }

    fn evidence(&self, i: usize, k: usize) -> u32 {
        let f = &self.graph.facets[k];
        let common = f.works.len().max(1);
        let rarity = (self.graph.titles / common).max(1).ilog2().min(8);
        let weight = match f.kind {
            FacetKind::Credit(p) if f.key.ends_with(":Cast") => {
                let order = self.graph.works[i]
                    .credits
                    .iter()
                    .find(|c| c.person == p && c.role() == "Cast")
                    .and_then(|c| c.order);
                match order {
                    Some(0..=2) => 92,
                    Some(3..=9) => 78,
                    _ => 56,
                }
            }
            _ => f.weight,
        };
        weight * (12 + rarity)
    }

    fn shared(&self, i: usize) -> Vec<usize> {
        let mut keys = self.graph.works[i]
            .features
            .iter()
            .filter(|k| self.features.contains(k))
            .copied()
            .collect::<Vec<_>>();
        keys.sort_unstable_by_key(|&k| (Reverse(self.evidence(i, k)), k));
        keys
    }

    fn score(&self, i: usize) -> u32 {
        self.score_shared(i, &self.shared(i))
    }

    fn score_shared(&self, i: usize, shared: &[usize]) -> u32 {
        let mut people = HashSet::new();
        shared
            .iter()
            .copied()
            .filter(|&k| match self.graph.facets[k].kind {
                FacetKind::Credit(p) => people.insert(p),
                _ => true,
            })
            .take(4)
            .enumerate()
            .map(|(at, k)| self.evidence(i, k) / (at as u32 + 1))
            .sum()
    }

    fn sorted(&self, pattern: Pattern) -> Vec<usize> {
        let mut matches = pattern
            .members(self.graph)
            .filter(|&i| self.allows(i))
            .collect::<Vec<_>>();
        matches.sort_by_cached_key(|&i| {
            (Reverse(self.score(i)), &self.graph.works[i].search, i)
        });
        matches
    }
}

// One work can have hundreds of credits. Keep just the strongest two
// *different people* on each side. A clash of identity can invalidate at
// most one of them. A broad subject needs a second subject supporting
// the same side. Neither the opposite seed nor a strong cast member on
// that side can supply this second clue.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Support {
    strength: u32,
    key: Reverse<Pattern>,
    person: Option<i64>,
}

#[derive(Default)]
struct Side {
    people: [Option<Support>; 2],
    topic: Option<Support>,
    broad: [Option<Support>; 2],
}

impl Side {
    /// Keep at most one entry per identity. A new first place displaces
    /// the old second place unless it improves on the first itself.
    fn offer_distinct(
        slots: &mut [Option<Support>; 2],
        value: Support,
        same: impl FnOnce(Support) -> bool,
    ) {
        let [first, second] = *slots;
        if first.is_some_and(same) {
            slots[0] = first.max(Some(value));
        } else if Some(value) > first {
            *slots = [Some(value), first];
        } else {
            slots[1] = second.max(Some(value));
        }
    }

    fn offer(&mut self, value: Support, graph: &Catalog) {
        if value.person.is_some() {
            Self::offer_distinct(&mut self.people, value, |v| {
                v.person == value.person
            });
        } else if graph.facets[value.key.0.first].broad {
            let subject = |v: Support| {
                catalog::subject_name(&graph.facets[v.key.0.first].key)
            };
            Self::offer_distinct(&mut self.broad, value, |v| {
                subject(v) == subject(value)
            });
        } else {
            self.topic = self.topic.max(Some(value));
        }
    }

    fn subject(&self, graph: &Catalog) -> Option<Support> {
        if self.topic.is_some() {
            return self.topic;
        }
        let [Some(a), Some(b)] = self.broad else {
            return None;
        };
        let pair = Pattern::pair(graph, a.key.0.first, b.key.0.first)?;
        if pair.key(graph).len() > 256 {
            return None;
        }
        Some(Support {
            strength: a.strength.min(b.strength),
            key: Reverse(pair),
            person: None,
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct Pair {
    weak: u32,
    strong: u32,
    left: Reverse<Pattern>,
    right: Reverse<Pattern>,
}

impl Pair {
    fn new(l: Support, r: Support) -> Self {
        Self {
            weak: l.strength.min(r.strength),
            strong: l.strength.max(r.strength),
            left: l.key,
            right: r.key,
        }
    }
}

impl Selection<'_> {
    fn bridges(&self, i: usize, a: usize, b: usize) -> [Option<Pair>; 4] {
        let mut left = Side::default();
        let mut right = Side::default();
        let mut common = None;
        let mut shared_subjects = Side::default();
        for &k in &self.graph.works[i].features {
            let f = &self.graph.facets[k];
            if !f.subject_or_credit() || !self.features.contains(&k) {
                continue;
            }
            let side = |seed: usize| {
                self.graph.works[seed].features.binary_search(&k).ok().map(
                    |_| Support {
                        strength: self
                            .evidence(i, k)
                            .min(self.evidence(seed, k)),
                        key: Reverse(Pattern::single(k)),
                        person: match f.kind {
                            FacetKind::Credit(p) => Some(p),
                            _ => None,
                        },
                    },
                )
            };
            match (side(a), side(b)) {
                (Some(l), Some(_)) if f.broad => {
                    shared_subjects.offer(l, self.graph)
                }
                (Some(l), Some(r)) => {
                    common = common.max(Some(Pair::new(l, r)))
                }
                (Some(l), None) => left.offer(l, self.graph),
                (None, Some(r)) => right.offer(r, self.graph),
                _ => {}
            }
        }
        let mut credits = None;
        for l in left.people.into_iter().flatten() {
            for r in right.people.into_iter().flatten() {
                if l.person != r.person {
                    credits = credits.max(Some(Pair::new(l, r)));
                }
            }
        }
        let pair = |x: Option<Support>, y: Option<Support>| {
            x.zip(y).map(|(l, r)| Pair::new(l, r))
        };
        let left_subject = left.subject(self.graph);
        let right_subject = right.subject(self.graph);
        let mixed = pair(left.people[0], right_subject)
            .max(pair(left_subject, right.people[0]));
        if common.is_none()
            && let Some(shared) = shared_subjects.subject(self.graph)
        {
            common = Some(Pair::new(shared, shared));
        }
        [credits, mixed, pair(left_subject, right_subject), common]
    }
}

impl Explore<'_> {
    pub(super) fn selection(&self) -> Selection<'_> {
        let r = self.request;
        let graph = self.catalog;
        let lookup = |id: &MediaID| graph.ids.get(id).copied();
        let mut seeds = HashSet::new();
        for node in [Some(r.source), r.other].into_iter().flatten() {
            match node {
                Node::Work(id) => {
                    seeds.extend(lookup(&id));
                }
                Node::Person(_) => {}
                Node::Collection(_) => {
                    if let Some((_, ids)) = &self.viewer.shelf {
                        seeds.extend(
                            ids.iter()
                                .filter_map(lookup)
                                .filter(|&i| !graph.works[i].episode()),
                        );
                    }
                }
            }
        }
        let omitted = r
            .omit
            .iter()
            .filter_map(|n| match n {
                Node::Work(id) => lookup(id),
                _ => None,
            })
            .collect();
        let mut features = HashSet::new();
        let mut known_directors = !seeds.is_empty();
        let mut known_genres = !seeds.is_empty();
        let mut people = HashSet::new();
        let mut genres = HashSet::new();
        let mut franchises = HashSet::new();
        let without = r
            .filters
            .without
            .as_deref()
            .and_then(|key| graph.pattern(key));
        for &i in &seeds {
            let w = &graph.works[i];
            features.extend(
                w.features
                    .iter()
                    .copied()
                    .filter(|&k| {
                        let facet = &graph.facets[k];
                        !facet.redundant && !matches!(facet.kind,
                            FacetKind::Credit(p) if r.omit.contains(&Node::Person(p)))
                    }),
            );
            franchises.extend(w.franchise.as_deref());
            people.extend(directors(w));
            known_directors &= directors(w).next().is_some();
            let genre = || {
                w.features
                    .iter()
                    .copied()
                    .filter(|&k| graph.facets[k].kind == FacetKind::Genre)
            };
            known_genres &= genre().next().is_some();
            genres.extend(genre());
        }
        Selection {
            graph,
            viewer: self.viewer,
            filters: &r.filters,
            seeds,
            omitted,
            features,
            directors: people,
            genres,
            franchises,
            without,
            known_directors,
            known_genres,
        }
    }

    fn suggestions(&self, pattern: Pattern, detail: String) -> Group {
        let key = pattern.key(self.catalog);
        let kind = if self.catalog.facets[pattern.first].credit() {
            Kind::Credits
        } else {
            Kind::Similarity
        };
        let mut g = group(kind, pattern.label(self.catalog), detail);
        g.interest = Some(self.interest(&key));
        if self.request.topic.as_ref() != Some(&key) {
            g.actions.push(self.keep(&key, "See all matches"));
            if self.request.filters.without.is_none() {
                let mut next = step(self.request, View::Explore);
                next.filters.without = Some(key);
                g.actions.push(action("Skip this reason", next));
            }
        }
        if let Some(second) = pattern.second {
            for index in [pattern.first, second] {
                let f = &self.catalog.facets[index];
                g.actions
                    .push(self.keep(&f.key, &format!("Keep {}", f.label)));
            }
        }
        g
    }

    pub(super) fn by_topic(&self, out: &mut Response) {
        let s = self.selection();
        let Some(key) = self.request.topic.as_ref() else {
            return;
        };
        let Some(pattern) = self.catalog.pattern(key) else {
            return;
        };
        // The group carries the full credit (also as a fallback for older
        // clients). Don't repeat a flattened list of names above its label.
        out.title = "Matching titles".into();
        let mut g = self
            .suggestions(pattern, "Other titles with this connection".into());
        let choices = s.sorted(pattern);
        if choices.is_empty() {
            g.detail = "No other matching titles with these filters.".into();
            g.shared.push(
                pattern.explain(self.catalog, "Selected connection".into()),
            );
            out.groups.push(g);
            return;
        }
        let index = out.groups.len();
        self.page(out, g, &choices, |&i| {
            let mut card = self.card(self.catalog.works[i].node());
            let mut next = Request::new(self.catalog.works[i].node());
            next.topic = Some(key.clone());
            next.filters = self.request.filters.clone();
            card.actions.push(action("Keep this reason", next));
            card
        });
        if let Some(group) = out.groups.get_mut(index) {
            self.explain_matches(&s, pattern, group);
        }
    }

    pub(super) fn related(&self, out: &mut Response, id: MediaID) {
        let s = self.selection();
        let seed = &self.catalog.works[self.catalog.ids[&id]];
        out.detail =
            "Choose a connection to explore, or bring a second title.".into();
        let mut groups = seed
            .features
            .iter()
            .copied()
            .filter(|&k| {
                let f = &self.catalog.facets[k];
                !f.redundant
                    && f.works.len() > usize::from(!seed.episode())
                    && f.kind != FacetKind::Period
            })
            .collect::<Vec<_>>();
        groups.sort_unstable_by_key(|&k| {
            (Reverse(s.evidence(self.catalog.ids[&id], k)), k)
        });

        // Reserve a visible place for each direction. A creative team gets
        // one lead suggestion even when three of its members worked together.
        let mut used = HashSet::new();
        let mut franchises = HashSet::new();
        let mut row = Vec::new();
        let mut count = [0usize; 3];
        if let Some(franchise) = &seed.franchise {
            franchises.insert(franchise);
        }
        if let Some(g) = self.cluster(&s, &groups, false) {
            for card in &g.items {
                if let Some(link) = &card.open {
                    let id = self.catalog.ids[&link.media_id];
                    used.insert(id);
                    franchises
                        .extend(self.catalog.works[id].franchise.as_ref());
                }
            }
            out.groups.push(g);
        }
        for k in groups {
            let f = &self.catalog.facets[k];
            let category = if f.credit() {
                0
            } else if f.subject_or_credit() {
                1
            } else {
                2
            };
            if count[category] >= [2, 3, 1][category]
                || (category == 2 && out.groups.len() >= 3)
            {
                continue;
            }
            let candidates = s.sorted(Pattern::single(k));
            if self.viewer.related.is_some()
                && f.subject_or_credit()
                && !f.broad
            {
                // Reuse the existing sorted postings. The preview shows at
                // most two of these, even for a large body of work.
                row.extend(candidates.iter().copied().take(related::PREVIEW));
            }
            let mut g = self.suggestions(
                Pattern::single(k),
                match f.kind {
                    FacetKind::Credit(_) => "Shared credit",
                    FacetKind::Motif => {
                        "A theme suggested by keywords or the synopsis"
                    }
                    FacetKind::Topic => "Shared subject",
                    _ => "Shared genre and other details",
                }
                .into(),
            );
            // Spend the second slot on a different genre when possible.
            for slot in 0..2 {
                let mut best = None;
                for &i in &candidates {
                    let w = &self.catalog.works[i];
                    if used.contains(&i)
                        || !f.subject_or_credit() && s.shared(i).len() < 2
                        || f.broad
                            && !s.shared(i).iter().any(|&other| {
                                other != k
                                    && self.catalog.facets[other]
                                        .subject_or_credit()
                            })
                    {
                        continue;
                    }
                    let repeat = w
                        .franchise
                        .as_ref()
                        .is_some_and(|key| franchises.contains(key));
                    let cross = w.features.iter().any(|&id| {
                        self.catalog.facets[id].kind == FacetKind::Genre
                    }) && !w
                        .features
                        .iter()
                        .any(|id| s.genres.contains(id));
                    let priority = (!repeat, slot == 1 && cross);
                    if best.is_none_or(|(p, _)| priority > p) {
                        best = Some((priority, i));
                    }
                    if priority == (true, slot == 1) {
                        break;
                    }
                }
                let Some((_, i)) = best else {
                    break;
                };
                used.insert(i);
                if let Some(series) = &self.catalog.works[i].franchise {
                    franchises.insert(series);
                }
                g.items.push(self.card(self.catalog.works[i].node()));
            }
            if !g.items.is_empty() {
                self.explain_matches(&s, Pattern::single(k), &mut g);
                count[category] += 1;
                out.groups.push(g);
            }
        }
        if let Some((source, provider)) = &self.viewer.related {
            out.related = s.related_titles(*source, provider, &row);
        }
    }

    pub(super) fn between(&self, out: &mut Response, a: MediaID, b: MediaID) {
        let s = self.selection();
        let first = &self.catalog.works[self.catalog.ids[&a]];
        let second = &self.catalog.works[self.catalog.ids[&b]];
        out.detail = "Each film needs a reason from both choices.".into();
        let mut choices = [vec![], vec![], vec![], vec![]];
        let mut seen = HashSet::new();
        for &k in &first.features {
            let f = &self.catalog.facets[k];
            if f.redundant || !f.subject_or_credit() {
                continue;
            }
            for &i in &f.works {
                if !seen.insert(i)
                    || !s.allows(i)
                    || self.catalog.works[i].series()
                {
                    continue;
                }
                let bridges =
                    s.bridges(i, self.catalog.ids[&a], self.catalog.ids[&b]);
                if bridges.iter().all(Option::is_none) {
                    continue;
                }
                let score = s.score(i);
                for (list, evidence) in choices.iter_mut().zip(bridges) {
                    if let Some(pair) = evidence {
                        list.push((
                            Reverse((pair.weak, pair.strong, score)),
                            i,
                            pair.left.0,
                            pair.right.0,
                        ));
                    }
                }
            }
        }
        let mut shown = HashSet::new();
        for (at, list) in choices.iter_mut().enumerate() {
            list.sort_unstable();
            let mut g = match at {
                0 => group(
                    Kind::Credits,
                    "Between the two",
                    "A different shared credit on each side",
                ),
                1 => group(
                    Kind::Similarity,
                    "A credit and a theme",
                    "One title shares a person, the other a subject",
                ),
                2 => group(
                    Kind::Similarity,
                    "A different way in",
                    "A suggested theme from each film",
                ),
                _ => group(
                    Kind::Shared,
                    "Common ground",
                    "Something all three titles share",
                ),
            };
            for &(_, i, left, right) in list.iter() {
                if !shown.insert(i) {
                    continue;
                }
                let mut card = self.card(self.catalog.works[i].node());
                if at == 3 {
                    card.evidence.push(left.explain(
                        self.catalog,
                        "Shared by all three titles".into(),
                    ));
                    card.reasons.push(left.label(self.catalog));
                    card.actions.push(self.keep(
                        &left.key(self.catalog),
                        "Explore this connection",
                    ));
                } else {
                    for (seed, pattern) in [(first, left), (second, right)] {
                        card.evidence.push(pattern.explain(
                            self.catalog,
                            format!("With {}", self.pick_title(seed)),
                        ));
                        let label = pattern.label(self.catalog);
                        card.reasons.push(format!("{} · {label}", seed.title));
                        card.actions.push(
                            self.keep(&pattern.key(self.catalog), &label),
                        );
                    }
                }
                g.items.push(card);
                if g.items.len() == 3 {
                    break;
                }
            }
            if !g.items.is_empty() {
                out.groups.push(g);
            }
        }
        if shown.is_empty() {
            out.notice = Some("No film connects both choices with these filters. You can still trace their credits.".into());
        }
    }

    pub(super) fn shelf(&self, out: &mut Response) -> Result<()> {
        let s = self.selection();
        let n = s.seeds.len();
        if n < 2 {
            out.notice = Some("Two or more different, available titles are needed to find a pattern.".into());
            return Ok(());
        }
        out.detail = format!(
            "Patterns in {n} titles compared with the rest of your library."
        );
        let mut ranked = vec![];
        for &k in &s.features {
            let f = &self.catalog.facets[k];
            if !f.subject_or_credit() {
                continue;
            }
            let mut families = HashSet::new();
            let mut count = 0;
            for &i in &f.works {
                if s.seeds.contains(&i) {
                    let w = &self.catalog.works[i];
                    families.insert((
                        w.franchise.as_deref(),
                        w.franchise.is_none().then_some(i),
                    ));
                    count += 1;
                }
            }
            if families.len() < 2 {
                continue;
            }
            let others = self.catalog.titles.saturating_sub(n);
            let outside = f.works.len() - count;
            // Smooth both the hits and misses to avoid overrating rare
            // accidents on tiny shelves. Compare by integer lift.
            let lift = 1000u64 * (count + 1) as u64 * (others + 2) as u64
                / ((outside + 1) as u64 * (n + 2) as u64);
            if lift <= 1000 {
                continue;
            }
            ranked.push((
                Reverse(lift * f.weight as u64 * count as u64),
                k,
                count,
                outside,
                others,
            ));
        }
        ranked.sort_unstable();
        let mut used = HashSet::new();
        let candidates = ranked.iter().map(|(_, k, ..)| *k).collect::<Vec<_>>();
        if let Some(g) = self.cluster(&s, &candidates, true) {
            for card in &g.items {
                if let Some(link) = &card.open {
                    used.insert(self.catalog.ids[&link.media_id]);
                }
            }
            out.groups.push(g);
        }
        for (_, k, count, outside, others) in ranked {
            let pattern = Pattern::single(k);
            let mut g = self.suggestions(pattern,format!("{count} of {n} here · {outside} of {others} elsewhere. Shared by {}.",s.examples(pattern)));
            for i in s.sorted(Pattern::single(k)) {
                if !used.insert(i) {
                    continue;
                }
                g.items.push(self.card(self.catalog.works[i].node()));
                if g.items.len() == 2 {
                    break;
                }
            }
            if !g.items.is_empty() {
                self.explain_matches(&s, pattern, &mut g);
                out.groups.push(g);
            }
            if out.groups.len() == 5 {
                break;
            }
        }
        if out.groups.is_empty() {
            out.notice = Some("No distinctive pattern with an available addition. Try another collection or clear a filter.".into());
        }
        Ok(())
    }
}
