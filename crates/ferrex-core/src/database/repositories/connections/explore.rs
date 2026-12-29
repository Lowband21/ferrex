use super::*;

impl Catalog {
    pub(super) fn explore(
        &self,
        mut request: Request,
        viewer: &Viewer,
    ) -> Result<Response> {
        validate(&request)?;
        let node = |n: Node| {
            match n {
                Node::Work(id) => self.canonical(id).map(Node::Work),
                Node::Person(id) => self.people.contains_key(&id).then_some(n),
                Node::Collection(_) => viewer.shelf.is_some().then_some(n),
            }
            .ok_or_else(unavailable)
        };
        request.source = node(request.source)?;
        if let Some(other) = request.other {
            request.other = Some(node(other)?);
        }
        for omit in &mut request.omit {
            *omit = node(*omit)?;
            if *omit == request.source
                || Some(*omit) == request.other
                || matches!(*omit, Node::Collection(_))
            {
                return Err(invalid());
            }
        }
        if [&request.topic, &request.filters.without]
            .into_iter()
            .flatten()
            .any(|key| self.pattern(key).is_none())
        {
            return Err(unavailable());
        }
        validate(&request)?;
        Explore {
            request: &request,
            catalog: self,
            viewer,
        }
        .respond()
    }
}

impl Explore<'_> {
    pub(super) fn name(&self, node: Node) -> &str {
        if let (Node::Collection(_), Some((title, _))) =
            (node, &self.viewer.shelf)
        {
            return title;
        }
        self.catalog.name(node).unwrap_or_default()
    }

    /// Names can coincide across remakes or different library entries.
    pub(super) fn pick_title(&self, work: &Work) -> String {
        if let (Node::Work(a), Some(Node::Work(b))) =
            (self.request.source, self.request.other)
        {
            let first = &self.catalog.works[self.catalog.ids[&a]];
            let second = &self.catalog.works[self.catalog.ids[&b]];
            if first.title == second.title {
                let order = if work.id() == a {
                    "first pick"
                } else {
                    "second pick"
                };
                return format!("{} ({order})", work.title);
            }
        }
        work.title.clone()
    }

    pub(super) fn card(&self, node: Node) -> Card {
        let (subtitle, open) = match node {
            Node::Work(id) => {
                let w = &self.catalog.works[self.catalog.ids[&id]];
                (w.subtitle(), Some(w.link.clone()))
            }
            Node::Person(person) if self.request.view == View::Choose => {
                let works = &self.catalog.people[&person].works;
                let description = works
                    .iter()
                    .map(|&i| &self.catalog.works[i])
                    .find(|w| !self.request.omit.contains(&w.node()))
                    .map(|w| format!("{} · {}", w.jobs(person, None), w.title))
                    .unwrap_or_default();
                (description, None)
            }
            Node::Person(_) => (String::new(), None),
            Node::Collection(_) => unreachable!(),
        };
        let mut actions = vec![];
        if !matches!(self.request.view, View::Choose | View::Credits)
            && node != self.request.source
        {
            let mut explore = Request::new(node);
            explore.filters.hide_watched = self.request.filters.hide_watched;
            actions.push(action(
                if open.is_some() {
                    "Explore"
                } else {
                    "See credits"
                },
                explore,
            ));
        }
        Card {
            title: self.name(node).into(),
            subtitle,
            reasons: vec![],
            evidence: vec![],
            open,
            actions,
        }
    }

    pub(super) fn page<T>(
        &self,
        response: &mut Response,
        mut g: Group,
        values: &[T],
        make: impl Fn(&T) -> Card,
    ) {
        let start = self.request.page as usize * PAGE;
        if start >= values.len() {
            return;
        }
        g.items = values.iter().skip(start).take(PAGE).map(make).collect();
        if start + PAGE < values.len() && self.request.page < u16::MAX {
            let mut next = self.request.clone();
            if next.view == View::Profile {
                next.view = View::Explore;
            }
            next.page += 1;
            g.actions.push(action(
                format!("More · {} left", values.len() - start - PAGE),
                next,
            ));
        }
        response.groups.push(g);
    }

    fn respond(&self) -> Result<Response> {
        let r = self.request;
        let mut response = Response {
            related: vec![],
            profile: None,
            title: self.name(r.source).into(),
            detail: String::new(),
            actions: vec![],
            groups: vec![],
            notice: None,
            search_hint: None,
            coverage: self.catalog.coverage,
            authority: self.viewer.authority.clone(),
        };
        match r.view {
            View::Explore | View::Profile => self.explore(&mut response)?,
            View::Choose => self.choose(&mut response)?,
            View::Credits => self.credits(&mut response)?,
            View::Trace => {
                self.trace(&mut response, r.other.ok_or_else(invalid)?)
            }
            View::Filters => self.filters(&mut response),
            View::FirstRole
            | View::SecondRole
            | View::TraceFirstRole
            | View::TraceSecondRole => self.choose_role(&mut response)?,
            View::Following => self.following(&mut response),
        }
        if r.view == View::Explore
            && (r.filters.other_directors || r.filters.outside_genres)
            && let Some(why) = self.selection().filter_limitation()
        {
            response.notice = Some(why.into());
        }
        if response.groups.is_empty() && response.notice.is_none() {
            response.notice = Some(match r.view {
                View::Credits | View::Choose => "No matching credits or titles here. Try another name.",
                View::Following => "Follow a reason on a group to find it here after the next library scan.",
                _ if matches!(r.source,Node::Person(_)) => "No matching credit here. Try another role or trace a longer path.",
                _ => "No supported matches here. Change a filter or choose another title.",
            }.into());
        }
        Ok(response)
    }

    /// Start with the original cast for a collaboration search. After a
    /// path changes, excluded films should stay out of the picker.
    fn starting_work(&self) -> Option<&Work> {
        let r = self.request;
        match (r.source, r.other, r.omit.as_slice()) {
            (
                Node::Person(person),
                None | Some(Node::Person(_)),
                [Node::Work(id)],
            ) => {
                let w = &self.catalog.works[self.catalog.ids[id]];
                w.credits.iter().any(|c| c.person == person).then_some(w)
            }
            _ => None,
        }
    }

    fn explore(&self, out: &mut Response) -> Result<()> {
        let r = self.request;
        if r.topic.is_some() {
            self.filter_button(out);
            self.by_topic(out);
            return Ok(());
        }
        if !matches!(r.source, Node::Collection(_)) {
            let label = if r.other.is_some() {
                "Change second choice"
            } else if matches!(r.source, Node::Person(_)) {
                "Find a collaborator or title"
            } else {
                "Add a title or person"
            };
            out.actions.push(action(label, step(r, View::Choose)));
        }
        if let Some(end) = r.other {
            out.title = format!("{} + {}", self.name(r.source), self.name(end));
            let mixed = matches!(
                (r.source, end),
                (Node::Person(_), Node::Work(_))
                    | (Node::Work(_), Node::Person(_))
            );
            if !mixed {
                out.actions
                    .push(action("Trace credits", step(r, View::Trace)));
                self.roles(out);
            }
            if let (Node::Work(a), Node::Work(b)) = (r.source, end) {
                self.filter_button(out);
                if r.page == 0 {
                    self.between(out, a, b);
                }
            }
            // Mixed endpoints go straight to a path. Its own restore action
            // already controls omitted intermediaries.
            if !mixed && !r.omit.is_empty() {
                let mut all = step(r, View::Explore);
                all.omit.clear();
                let label = if self.starting_work().is_some() {
                    "Include starting work"
                } else {
                    "Restore skipped links"
                };
                out.actions.push(action(label, all));
                if !out.detail.is_empty() {
                    out.detail.push(' ');
                }
                out.detail.push_str(&format!(
                    "Skipping {}",
                    r.omit
                        .iter()
                        .map(|&n| self.name(n))
                        .collect::<Vec<_>>()
                        .join(", ")
                ));
            }
            self.intersections(out, end);
        } else {
            match r.source {
                Node::Work(id) => {
                    out.actions
                        .push(action("Cast & crew", step(r, View::Credits)));
                    self.filter_button(out);
                    self.related(out, id);
                }
                Node::Person(p) => {
                    out.profile = Some(Profile {
                        id: p,
                        title_count: self.catalog.people[&p].works.len(),
                        // Keep a new request kind out of the actions that older
                        // clients decode. It is offered only on a person page.
                        about: (r.view != View::Profile).then(|| {
                            let mut request = Request::new(r.source);
                            request.view = View::Profile;
                            request
                        }),
                        ..Profile::default()
                    });
                    self.roles(out);
                    let works = self.catalog.people[&p]
                        .works
                        .iter()
                        .copied()
                        .filter(|&i| {
                            let w = &self.catalog.works[i];
                            w.credits.iter().any(|c| {
                                c.person == p && c.matches(self.role(p))
                            })
                        })
                        .collect::<Vec<_>>();
                    self.page(
                        out,
                        group(
                            Kind::Credits,
                            "In your library",
                            "Series and episode credits are listed separately.",
                        ),
                        &works,
                        |&i| {
                            let w = &self.catalog.works[i];
                            let mut item = self.card(w.node());
                            let jobs = w.jobs(p, self.role(p));
                            item.evidence.push(Evidence {
                                scope: String::new(),
                                facts: vec![Fact {
                                    label: jobs.clone(),
                                    value: self.catalog.people[&p].name.clone(),
                                }],
                            });
                            item.reasons.push(jobs);
                            item
                        },
                    );
                }
                Node::Collection(_) => {
                    self.filter_button(out);
                    self.shelf(out)?;
                }
            }
        }
        if r.other.is_none() {
            out.actions
                .push(action("Following", step(r, View::Following)));
        }
        Ok(())
    }

    fn credits(&self, out: &mut Response) -> Result<()> {
        let r = self.request;
        let Node::Work(id) = r.source else {
            return Err(invalid());
        };
        let w = &self.catalog.works[self.catalog.ids[&id]];
        out.search_hint = Some("Search names or jobs".into());
        let text = fold(&r.text);
        let mut seen = HashSet::new();
        let credits = w
            .credits
            .iter()
            .filter(|c| {
                (self.catalog.people[&c.person].search.contains(&text)
                    || fold(&c.job).contains(&text))
                    && seen.insert(c.person)
            })
            .collect::<Vec<_>>();
        self.page(
            out,
            group(
                Kind::Credits,
                "Cast & crew",
                "Choose a person to find other work together.",
            ),
            &credits,
            |c| {
                let mut item = self.card(Node::Person(c.person));
                item.subtitle = w.jobs(c.person, None);
                let mut choose = Request::new(Node::Person(c.person));
                choose.view = View::Choose;
                choose.filters.first_role = Some(c.role().into());
                choose.omit = vec![w.node()];
                item.actions.push(action("Worked with…", choose));
                item.actions.push(action(
                    "All credits",
                    Request::new(Node::Person(c.person)),
                ));
                item
            },
        );
        Ok(())
    }

    fn choose(&self, out: &mut Response) -> Result<()> {
        let r = self.request;
        if matches!(r.source, Node::Collection(_)) {
            return Err(invalid());
        }
        out.title = format!("Connect {} with…", self.name(r.source));
        out.search_hint = Some("Search titles or people".into());
        let text = fold(&r.text);
        let mut options = Vec::new();
        let initial = self.starting_work();
        let selectable = |n: Node| n != r.source && !r.omit.contains(&n);
        if let Some(w) = initial.filter(|_| text.is_empty()) {
            let mut seen = HashSet::new();
            for c in &w.credits {
                if selectable(Node::Person(c.person)) && seen.insert(c.person) {
                    options.push(Node::Person(c.person));
                }
            }
            out.detail = format!(
                "Start with someone else from {} or search the library.",
                w.title
            );
        } else {
            let key = |s: &str| {
                if s == text {
                    0
                } else if s.starts_with(&text) {
                    1
                } else {
                    2
                }
            };
            let mut hits = Vec::new();
            for w in &self.catalog.works {
                if selectable(w.node())
                    && (!text.is_empty() || !w.episode())
                    && w.search.contains(&text)
                {
                    hits.push((
                        key(&w.search),
                        w.episode(),
                        w.search.as_str(),
                        w.id().as_uuid().as_u128(),
                        w.node(),
                    ));
                }
            }
            for (&p, person) in &self.catalog.people {
                if selectable(Node::Person(p))
                    && !text.is_empty()
                    && person.search.contains(&text)
                {
                    hits.push((
                        key(&person.search),
                        false,
                        person.search.as_str(),
                        p as u128,
                        Node::Person(p),
                    ));
                }
            }
            hits.sort_unstable_by_key(|&(rank, episode, name, id, _)| {
                (rank, episode, name, id)
            });
            options.extend(hits.into_iter().map(|(_, _, _, _, n)| n));
        }
        self.page(
            out,
            group(Kind::Choice, "In your library", ""),
            &options,
            |&node| {
                let mut item = self.card(node);
                let mut next = step(r, View::Explore);
                next.other = Some(node);
                next.filters.second_role = None;
                next.topic = None;
                if let (Some(w), Node::Person(p)) = (initial, node)
                    && let Some(c) = w.credits.iter().find(|c| c.person == p)
                {
                    item.subtitle = w.jobs(p, None);
                    next.filters.second_role = Some(c.role().into());
                }
                if !matches!((r.source, node), (Node::Work(_), Node::Work(_))) {
                    next.filters = Filters {
                        first_role: next.filters.first_role,
                        second_role: next.filters.second_role,
                        ..Default::default()
                    };
                }
                item.open = None;
                item.actions.push(action(
                    match (r.source, node) {
                        (Node::Work(_), Node::Work(_)) => "Find a film between",
                        (Node::Person(_), Node::Person(_)) => {
                            "Find shared work"
                        }
                        _ => "Trace credits",
                    },
                    next,
                ));
                if matches!(node, Node::Person(_))
                    && matches!(r.source, Node::Work(_))
                {
                    item.actions.push(action(
                        "Start with this person",
                        Request::new(node),
                    ));
                }
                item
            },
        );
        Ok(())
    }

    fn filter_button(&self, out: &mut Response) {
        let r = self.request;
        let mut active = vec![];
        if let Some(m) = r.filters.max_minutes {
            active.push(format!("≤ {m} min"));
        }
        if r.filters.hide_watched {
            active.push("Hide watched".into());
        }
        if r.filters.other_directors {
            active.push("Other directors".into());
        }
        if r.filters.outside_genres {
            active.push("Outside genres".into());
        }
        if r.filters.other_franchises {
            active.push("Other franchises".into());
        }
        if let Some(pattern) = r
            .filters
            .without
            .as_deref()
            .and_then(|key| self.catalog.pattern(key))
        {
            active.push(format!("Without {}", pattern.label(self.catalog)));
        }
        let label = if active.is_empty() {
            "Filters".into()
        } else {
            format!("Filters · {}", active.join(" · "))
        };
        out.actions.push(action(label, step(r, View::Filters)));
    }

    fn filters(&self, out: &mut Response) {
        let r = self.request;
        out.title = "Choose what changes".into();
        out.detail = "Limits apply to suggestions. Shared credits still show every match.".into();
        let mut time = group(
            Kind::Choice,
            "Time available",
            "Only films with a known runtime qualify for a time limit.",
        );
        for m in [
            None,
            Some(85),
            Some(100),
            Some(110),
            Some(120),
            Some(130),
            Some(150),
            Some(180),
        ] {
            let mut next = step(r, View::Explore);
            next.filters.max_minutes = m;
            let mut label = m.map_or_else(
                || "Any length".to_owned(),
                |m| format!("{m} min"),
            );
            if m == r.filters.max_minutes {
                label.push_str(" ✓");
            }
            time.actions.push(action(label, next));
        }
        let mut choices = group(
            Kind::Choice,
            "Try a different direction",
            "Hiding watched titles uses your completion records for this request.",
        );
        let mut watched = step(r, View::Explore);
        watched.filters.hide_watched = !r.filters.hide_watched;
        choices.actions.push(action(
            if r.filters.hide_watched {
                "Include watched"
            } else {
                "Hide watched"
            },
            watched,
        ));
        let mut genre = step(r, View::Explore);
        genre.filters.outside_genres = !r.filters.outside_genres;
        choices.actions.push(action(
            if r.filters.outside_genres {
                "Allow shared genres"
            } else {
                "Outside these genres"
            },
            genre,
        ));
        let mut directors = step(r, View::Explore);
        directors.filters.other_directors = !r.filters.other_directors;
        choices.actions.push(action(
            if r.filters.other_directors {
                "Allow same directors"
            } else {
                "Different directors"
            },
            directors,
        ));
        if r.filters.other_franchises || self.selection().has_franchises() {
            let mut next = step(r, View::Explore);
            next.filters.other_franchises = !r.filters.other_franchises;
            choices.actions.push(action(
                if r.filters.other_franchises {
                    "Include franchise matches"
                } else {
                    "Skip known franchise matches"
                },
                next,
            ));
        }
        if r.filters.without.is_some() {
            let mut next = step(r, View::Explore);
            next.filters.without = None;
            choices.actions.push(action("Restore skipped reason", next));
        }
        let mut reset = step(r, View::Explore);
        reset.filters = Filters::default();
        choices.actions.push(action("Clear filters", reset));
        out.groups.extend([time, choices]);
    }

    pub(super) fn interest(&self, key: &str) -> InterestUpdate {
        InterestUpdate {
            expected: self.viewer.authority.clone(),
            topic: key.into(),
            follow: !self.viewer.following.contains(key),
        }
    }

    pub(super) fn keep(&self, key: &str, label: &str) -> Action {
        let mut next = step(self.request, View::Explore);
        next.topic = Some(key.into());
        action(label, next)
    }

    fn following(&self, out: &mut Response) {
        out.title = "Following".into();
        out.detail = "Private to your account. Open an interest to see current matches, including new arrivals.".into();
        for key in &self.viewer.following {
            let Some(pattern) = self.catalog.pattern(key) else {
                continue;
            };
            let mut g = group(Kind::Interest, pattern.label(self.catalog), "");
            g.shared
                .push(pattern.explain(self.catalog, "Saved connection".into()));
            let mut explore = self.keep(key, "Find titles");
            explore.request.filters = Filters::default();
            g.actions.push(explore);
            g.interest = Some(self.interest(key));
            out.groups.push(g);
        }
        for id in &self.viewer.unavailable_interests {
            let mut g = group(
                Kind::Interest,
                "Unavailable interest",
                "This reason is missing from your current library. Keep it for a future scan or unfollow it.",
            );
            g.interest = Some(InterestUpdate {
                expected: self.viewer.authority.clone(),
                topic: format!("saved:{id}"),
                follow: false,
            });
            out.groups.push(g);
        }
    }
}
