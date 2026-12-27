//! A bipartite graph keeps even a very large ensemble linear in the number
//! of credits. Roles narrow the incident edges of a selected person only.

use super::*;
use std::collections::VecDeque;

const MAX_EDGES: usize = 600_000;
const MAX_HOPS: usize = 12;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Route {
    Found(Vec<Node>),
    Missing,
    Limited,
}

impl Explore<'_> {
    pub(super) fn role(&self, person: i64) -> Option<&str> {
        let r = self.request;
        if r.source == Node::Person(person) {
            r.filters.first_role.as_deref()
        } else if r.other == Some(Node::Person(person)) {
            r.filters.second_role.as_deref()
        } else {
            None
        }
    }

    fn credited(&self, w: &Work, person: i64) -> bool {
        self.role(person).is_none_or(|role| {
            w.credits
                .iter()
                .any(|c| c.person == person && c.matches(Some(role)))
        })
    }

    /// Breadth first in complete levels. A series can be an explicit endpoint,
    /// never a shortcut between performers on different episodes.
    pub(super) fn route(&self, end: Node) -> Route {
        let start = self.request.source;
        let mut parent = HashMap::from([(start, start)]);
        let mut queue = VecDeque::from([(start, 0)]);
        let mut edges = 0;
        let mut limited = false;
        while let Some((node, depth)) = queue.pop_front() {
            if depth == MAX_HOPS {
                limited = true;
                continue;
            }
            let mut visit = |next: Node| {
                edges += 1;
                if edges > MAX_EDGES {
                    return Some(Route::Limited);
                }
                if self.request.omit.contains(&next)
                    || parent.contains_key(&next)
                {
                    return None;
                }
                parent.insert(next, node);
                if next == end {
                    let mut path = vec![next];
                    let mut at = node;
                    while at != start {
                        path.push(at);
                        at = parent[&at];
                    }
                    path.push(start);
                    path.reverse();
                    return Some(Route::Found(path));
                }
                queue.push_back((next, depth + 1));
                None
            };
            match node {
                Node::Work(id) => {
                    let w = &self.catalog.works[self.catalog.ids[&id]];
                    for c in &w.credits {
                        if c.matches(self.role(c.person))
                            && let Some(path) = visit(Node::Person(c.person))
                        {
                            return path;
                        }
                    }
                }
                Node::Person(person) => {
                    for &i in &self.catalog.people[&person].works {
                        let w = &self.catalog.works[i];
                        if (!w.series() || w.node() == end)
                            && self.credited(w, person)
                            && let Some(path) = visit(w.node())
                        {
                            return path;
                        }
                    }
                }
                Node::Collection(_) => return Route::Missing,
            }
        }
        if limited {
            Route::Limited
        } else {
            Route::Missing
        }
    }

    fn path_card(&self, path: &[Node], index: usize) -> Card {
        let node = path[index];
        let mut card = self.card(node);
        let mut roles = vec![];
        let mut facts = vec![];
        // Every label is evidence for this route. A general example from
        // someone's filmography might be the very work the viewer skipped.
        for &neighbor in
            path[..index].last().into_iter().chain(path.get(index + 1))
        {
            let (person, id) = match (node, neighbor) {
                (Node::Person(p), Node::Work(id))
                | (Node::Work(id), Node::Person(p)) => (p, id),
                _ => unreachable!("credit endpoints alternate"),
            };
            let work = &self.catalog.works[self.catalog.ids[&id]];
            let jobs = work.jobs(person, self.role(person));
            if matches!(node, Node::Person(_)) {
                roles.push(jobs);
            } else {
                let name = &self.catalog.people[&person].name;
                card.reasons.push(format!("{name} · {jobs}"));
                facts.push(Fact {
                    label: jobs,
                    value: name.clone(),
                });
            }
        }
        if !facts.is_empty() {
            card.evidence.push(Evidence {
                scope: String::new(),
                facts,
            });
        }
        if !roles.is_empty() {
            roles.dedup();
            card.subtitle = roles.join(" → ");
        }
        if index > 0
            && index + 1 < path.len()
            && self.request.omit.len() < MAX_OMIT
        {
            let mut skip = self.request.clone();
            skip.omit.push(node);
            card.actions.push(action("Find a path without this", skip));
        }
        card
    }

    pub(super) fn trace(&self, response: &mut Response, end: Node) {
        response.title = "Trace credits".into();
        response.detail =
            format!("{} → {}", self.name(self.request.source), self.name(end));
        self.roles(response);
        if !self.request.omit.is_empty() {
            let mut all = self.request.clone();
            all.omit.clear();
            response.actions.push(action("Restore skipped links", all));
        }
        match self.route(end) {
            Route::Found(path) => {
                let mut g = group(
                    Kind::Path,
                    "Shortest credit path",
                    "Only credits on available films or individual episodes can connect two people.",
                );
                // Let the viewer read the whole chain before scrolling through
                // the evidence. Cards below retain the full titles and roles.
                response.detail = path
                    .iter()
                    .map(|&node| {
                        let name = self.name(node);
                        if let Some((end, _)) = name.char_indices().nth(48) {
                            format!("{}…", &name[..end])
                        } else {
                            name.to_owned()
                        }
                    })
                    .collect::<Vec<_>>()
                    .join(" → ");
                g.items =
                    (0..path.len()).map(|i| self.path_card(&path, i)).collect();
                response.groups.push(g);
            }
            Route::Limited => {
                response.notice = Some("Reached the search limit. Try closer starting points or fewer exclusions.".into());
            }
            Route::Missing => {
                response.notice = Some("No path found in the available credits with these roles and exclusions.".into());
            }
        }
    }

    /// Compare the actual jobs of the same two person IDs on this page.
    /// A person can both act and direct on one film and only act on another.
    /// Keep the old complete captions for clients without scoped evidence.
    fn collaborations(&self, g: &mut Group, people: [i64; 2]) {
        let works: Vec<_> = g
            .items
            .iter()
            .filter_map(|card| card.open.as_ref())
            .map(|link| &self.catalog.works[self.catalog.ids[&link.media_id]])
            .collect();
        let size = works.len();
        if size == 0 || size != g.items.len() {
            return;
        }

        let mut shared = Vec::new();
        let names =
            people.map(|person| self.catalog.people[&person].name.as_str());
        for (position, person) in people.into_iter().enumerate() {
            let mut name = names[position].to_owned();
            if names[0] == names[1] {
                name.push_str(if position == 0 {
                    " (first pick)"
                } else {
                    " (second pick)"
                });
            }
            let role = self.role(person);
            let jobs: Vec<Vec<_>> = works
                .iter()
                .map(|work| work.job_names(person, role).collect())
                .collect();

            // Use exact jobs for the overlap, keeping first-title credit
            // order for display. The four-job limit is for rendering only.
            let mut common = HashSet::new();
            if size > 1 {
                common.extend(jobs[0].iter().copied());
                for list in &jobs[1..] {
                    let present = list.iter().copied().collect::<HashSet<_>>();
                    common.retain(|job| present.contains(job));
                }
                let label = if common.is_empty() {
                    "Role varies".into()
                } else {
                    jobs[0]
                        .iter()
                        .copied()
                        .filter(|job| common.contains(job))
                        .take(4)
                        .collect::<Vec<_>>()
                        .join(", ")
                };
                shared.push(Fact {
                    label,
                    value: name.clone(),
                });
            }
            for (card, roles) in g.items.iter_mut().zip(jobs) {
                let legacy = roles[..roles.len().min(4)].join(", ");
                card.reasons.push(format!("{name} · {legacy}"));
                let other = roles
                    .into_iter()
                    .filter(|job| !common.contains(job))
                    .take(4)
                    .collect::<Vec<_>>();
                if other.is_empty() {
                    continue;
                }
                if card.evidence.is_empty() {
                    let scope = if size > 1 { "On this title" } else { "" };
                    card.evidence.push(Evidence {
                        scope: scope.into(),
                        facts: Vec::new(),
                    });
                }
                card.evidence[0].facts.push(Fact {
                    label: other.join(", "),
                    value: name.clone(),
                });
            }
        }
        if !shared.is_empty() {
            let series = works.iter().all(|w| w.series());
            let noun = if series { "series" } else { "titles" };
            let scope = if size == 2 {
                format!("Credited on both {noun}")
            } else {
                format!("Credited on all {size} {noun} here")
            };
            g.shared.push(Evidence {
                scope,
                facts: shared,
            });
            if !series {
                g.detail.clear();
            }
        }
    }

    pub(super) fn intersections(&self, response: &mut Response, end: Node) {
        let r = self.request;
        match (r.source, end) {
            (Node::Person(a), Node::Person(b)) => {
                let mut shared = vec![];
                let mut series = vec![];
                for &i in &self.catalog.people[&a].works {
                    let w = &self.catalog.works[i];
                    if r.omit.contains(&w.node())
                        || !self.credited(w, a)
                        || !w
                            .credits
                            .iter()
                            .any(|c| c.person == b && c.matches(self.role(b)))
                    {
                        continue;
                    }
                    if w.series() {
                        series.push(i);
                    } else {
                        shared.push(i);
                    }
                }
                let at = response.groups.len();
                let make = |i: &usize| self.card(self.catalog.works[*i].node());
                self.page(
                    response,
                    group(
                        Kind::Credits,
                        "Films and episodes together",
                        "Both people have a credit on the same work.",
                    ),
                    &shared,
                    make,
                );
                self.page(response,group(Kind::Credits,"On the same series",
                    "Series credits alone do not establish a shared episode."),&series,make);
                for g in &mut response.groups[at..] {
                    self.collaborations(g, [a, b]);
                }
            }
            (Node::Work(a), Node::Work(b)) => {
                let first = &self.catalog.works[self.catalog.ids[&a]];
                let second = &self.catalog.works[self.catalog.ids[&b]];
                let second_people = second
                    .credits
                    .iter()
                    .map(|c| c.person)
                    .collect::<HashSet<_>>();
                let mut seen = HashSet::new();
                let shared = first
                    .credits
                    .iter()
                    .filter_map(|c| {
                        (second_people.contains(&c.person)
                            && seen.insert(c.person)
                            && !r.omit.contains(&Node::Person(c.person)))
                        .then_some(c.person)
                    })
                    .collect::<Vec<_>>();
                self.page(
                    response,
                    group(
                        Kind::Credits,
                        "People in common",
                        "Their jobs can differ across the two titles.",
                    ),
                    &shared,
                    |&person| {
                        let mut card = self.card(Node::Person(person));
                        let mut facts = Vec::new();
                        for w in [first, second] {
                            let jobs = w.jobs(person, None);
                            card.reasons.push(format!("{} · {jobs}", w.title));
                            facts.push(Fact {
                                label: self.pick_title(w),
                                value: jobs,
                            });
                        }
                        card.evidence.push(Evidence {
                            scope: "Roles by title".into(),
                            facts,
                        });
                        card
                    },
                );
            }
            _ => self.trace(response, end),
        }
    }

    pub(super) fn roles(&self, response: &mut Response) {
        let roles = if self.request.view == View::Trace {
            [View::TraceFirstRole, View::TraceSecondRole]
        } else {
            [View::FirstRole, View::SecondRole]
        };
        for (at, view) in [
            (Some(self.request.source), roles[0]),
            (self.request.other, roles[1]),
        ] {
            if let Some(Node::Person(p)) = at {
                response.actions.push(action(
                    format!(
                        "{} · {}",
                        self.catalog.people[&p].name,
                        self.role(p).unwrap_or("Any role")
                    ),
                    step(self.request, view),
                ));
            }
        }
    }

    pub(super) fn choose_role(&self, response: &mut Response) -> Result<()> {
        let r = self.request;
        let first = matches!(r.view, View::FirstRole | View::TraceFirstRole);
        let trace =
            matches!(r.view, View::TraceFirstRole | View::TraceSecondRole);
        let Some(Node::Person(person)) =
            (if first { Some(r.source) } else { r.other })
        else {
            return Err(invalid());
        };
        let info = &self.catalog.people[&person];
        response.title = info.name.clone();
        response.detail =
            "Choose a credit. Cast includes guest appearances.".into();
        let mut roles = BTreeSet::new();
        for &i in &info.works {
            for c in &self.catalog.works[i].credits {
                if c.person == person {
                    roles.insert(c.role());
                }
            }
        }
        let mut g = group(Kind::Choice, "Credit role", "");
        for role in std::iter::once(None).chain(roles.into_iter().map(Some)) {
            let mut next =
                step(r, if trace { View::Trace } else { View::Explore });
            if first {
                next.filters.first_role = role.map(str::to_owned);
            } else {
                next.filters.second_role = role.map(str::to_owned);
            }
            g.actions.push(action(role.unwrap_or("Any role"), next));
        }
        response.groups.push(g);
        Ok(())
    }
}
