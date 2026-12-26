//! Find small recurring teams and pairs of subjects on demand. A pair is
//! reusable because its meaning is two stable evidence keys, never a list of
//! members from an old scan. We intersect postings only for this selection.
use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(in super::super) struct Pattern {
    pub(super) first: usize,
    pub(super) second: Option<usize>,
}

impl Pattern {
    pub(super) fn single(first: usize) -> Self {
        Self {
            first,
            second: None,
        }
    }

    pub(super) fn pair(graph: &Catalog, x: usize, y: usize) -> Option<Self> {
        let a = &graph.facets[x];
        let b = &graph.facets[y];
        // A person with two jobs is one person. A synopsis label and the
        // keyword that triggered it must not corroborate each other either.
        match (a.kind, b.kind) {
            (FacetKind::Credit(p), FacetKind::Credit(q)) if p != q => {}
            (FacetKind::Motif, FacetKind::Motif) if x != y => {}
            (FacetKind::Topic, FacetKind::Topic)
                if catalog::subject_name(&a.key)
                    != catalog::subject_name(&b.key) => {}
            _ => return None,
        }
        let (first, second) = if a.key < b.key { (x, y) } else { (y, x) };
        Some(Self {
            first,
            second: Some(second),
        })
    }

    pub(super) fn key(&self, graph: &Catalog) -> String {
        let a = &graph.facets[self.first].key;
        match self.second {
            Some(i) => format!("pair:{}:{a}{}", a.len(), graph.facets[i].key),
            None => a.clone(),
        }
    }
    pub(in super::super) fn label(&self, graph: &Catalog) -> String {
        let a = &graph.facets[self.first].label;
        match self.second {
            Some(i) => format!("{a} + {}", graph.facets[i].label),
            None => a.clone(),
        }
    }

    pub(super) fn includes(&self, w: &Work) -> bool {
        w.features.binary_search(&self.first).is_ok()
            && self
                .second
                .is_none_or(|k| w.features.binary_search(&k).is_ok())
    }

    pub(super) fn contains(&self, k: usize) -> bool {
        self.first == k || self.second == Some(k)
    }

    pub(super) fn members(
        self,
        graph: &Catalog,
    ) -> impl Iterator<Item = usize> + '_ {
        let mut primary = self.first;
        let mut extra = self.second;
        if let Some(second) = self.second
            && graph.facets[primary].works.len()
                > graph.facets[second].works.len()
        {
            primary = second;
            extra = Some(self.first);
        }
        graph.facets[primary]
            .works
            .iter()
            .copied()
            .filter(move |&i| {
                extra.is_none_or(|k| {
                    graph.works[i].features.binary_search(&k).is_ok()
                })
            })
    }
}

impl Catalog {
    pub(in super::super) fn pattern(&self, key: &str) -> Option<Pattern> {
        if let Some(&k) = self.topics.get(key) {
            return Some(Pattern::single(k));
        }
        let (size, keys) = key.strip_prefix("pair:")?.split_once(':')?;
        let (a, b) = keys.split_at_checked(size.parse().ok()?)?;
        let pair =
            Pattern::pair(self, *self.topics.get(a)?, *self.topics.get(b)?)?;
        (pair.key(self) == key).then_some(pair)
    }
}

impl Explore<'_> {
    pub(super) fn cluster(
        &self,
        s: &Selection<'_>,
        ordered: &[usize],
        shelf: bool,
    ) -> Option<Group> {
        let graph = self.catalog;
        let total = graph.titles;
        let n = s.seeds.len();
        if total < 4 || n == 0 {
            return None;
        }
        // At most 132 intersections, regardless of ensemble or shelf size.
        let mut ranked = vec![];
        for people in [true, false] {
            let keys = ordered
                .iter()
                .copied()
                .filter(|&k| {
                    let f = &graph.facets[k];
                    f.subject_or_credit()
                        && f.credit() == people
                        && f.works.len() >= 3
                })
                .take(12)
                .collect::<Vec<_>>();
            for (at, &x) in keys.iter().enumerate() {
                for &y in &keys[at + 1..] {
                    let Some(pair) = Pattern::pair(graph, x, y) else {
                        continue;
                    };
                    let a = &graph.facets[x];
                    let b = &graph.facets[y];
                    let expected = a.works.len() as u64 * b.works.len() as u64;
                    let possible = a.works.len().min(b.works.len()) as u64;
                    if possible * (total as u64) * 4 < expected * 5
                        || pair.key(graph).len() > 256
                    {
                        continue;
                    }
                    let mut support = 0usize;
                    let mut inside = 0usize;
                    let mut families = HashSet::new();
                    let mut has_addition = false;
                    for i in pair.members(graph) {
                        support += 1;
                        let seed = s.seeds.contains(&i);
                        if seed {
                            inside += 1;
                        }
                        if (!shelf || seed) && families.len() < 2 {
                            let family = graph.works[i].franchise.as_deref();
                            families.insert((
                                family,
                                family.is_none().then_some(i),
                            ));
                        }
                        if !has_addition && !seed {
                            has_addition = s.allows(i);
                        }
                    }
                    if support < 3
                        || families.len() < 2
                        || !has_addition
                        || shelf && inside < 2
                        || !people
                            && (support == a.works.len()
                                || support == b.works.len())
                    {
                        continue;
                    }
                    // A team must recur at least 25% more often than the two
                    // credits would independently. Prefer support over a rare
                    // coincidence by smoothing lift toward one.
                    let observed = support as u64 * total as u64;
                    if observed * 4 < expected * 5 {
                        continue;
                    }
                    let lift = 1000 * (observed + total as u64)
                        / (expected + total as u64);
                    let local = if shelf {
                        let inside_rate = 1000
                            * (inside + 1) as u64
                            * (total - n + 2) as u64
                            / ((support - inside + 1) as u64 * (n + 2) as u64);
                        if inside_rate <= 1000 {
                            continue;
                        }
                        inside_rate
                    } else {
                        1000
                    };
                    let score = lift
                        .saturating_mul(local)
                        .saturating_mul(a.weight.min(b.weight) as u64);
                    ranked.push((Reverse(score), x, y, support, inside));
                }
            }
        }
        let (_, x, y, support, inside) = ranked.into_iter().min()?;
        let pair = Pattern::pair(graph, x, y)?;
        let detail = if shelf {
            format!(
                "Both appear in {inside} of {n} here · {} of {} elsewhere. Shared by {}.",
                support - inside,
                total - n,
                s.examples(pair)
            )
        } else if graph.facets[x].credit() {
            format!(
                "Recurring team · Both credits appear on {support} titles across your library"
            )
        } else {
            format!("Overlapping subjects · {support} titles share both themes")
        };
        let mut g = self.suggestions(pair, detail);
        for i in s.sorted(pair).into_iter().take(2) {
            let other = s
                .shared(i)
                .into_iter()
                .filter(|&k| !pair.contains(k))
                .collect::<Vec<_>>();
            g.items.push(self.suggestion(i, &other));
        }
        Some(g)
    }
}
