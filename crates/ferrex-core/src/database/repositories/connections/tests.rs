use super::*;
use ferrex_model::{EpisodeID, MovieID, SeriesID};
use uuid::Uuid;

fn film(n: u128) -> MediaID {
    MediaID::Movie(MovieID(Uuid::from_u128(n)))
}
fn item(n: u128) -> Node {
    Node::Work(film(n))
}
fn work(
    n: u128,
    title: &str,
    credits: &[(i64, &str)],
    keys: &[&str],
    minutes: u16,
) -> Source {
    Source {
        link: Link {
            media_id: film(n),
            library_id: Uuid::from_u128(99),
            series_id: None,
            season_id: None,
            poster_iid: None,
        },
        identity: Some(format!("movie:{n}")),
        title: title.into(),
        year: Some(2015),
        minutes: Some(minutes),
        keywords: keys.iter().map(|s| s.to_string()).collect(),
        genres: vec!["Drama".into()],
        overview: String::new(),
        franchise: None,
        credits: credits
            .iter()
            .enumerate()
            .map(|(index, &(person, job))| {
                (
                    person,
                    format!("Person {person}"),
                    job.into(),
                    Some(index as i32),
                )
            })
            .collect(),
    }
}

fn corpus() -> Vec<Source> {
    vec![
        work(
            1,
            "Signal",
            &[(10, "Director"), (11, "Director of Photography")],
            &["first contact"],
            116,
        ),
        work(
            2,
            "Shift",
            &[(12, "Cast"), (13, "Cast"), (14, "Director")],
            &["night shift"],
            100,
        ),
        work(3, "Two sides", &[(10, "Director"), (12, "Cast")], &[], 164),
        work(
            4,
            "Detour",
            &[
                (11, "Director of Photography"),
                (13, "Cast"),
                (15, "Director"),
            ],
            &[],
            125,
        ),
        work(
            5,
            "Radio",
            &[(16, "Director")],
            &["first contact", "night shift", "audio recording"],
            91,
        ),
        work(
            6,
            "Far away",
            &[(10, "Director"), (11, "Director of Photography")],
            &["first contact"],
            90,
        ),
        work(7, "Outside", &[(17, "Director")], &["audio recording"], 95),
        work(8, "Camera", &[(11, "Cast"), (12, "Director")], &[], 94),
        work(9, "Background", &[], &[], 89),
    ]
}

fn suggestions(r: &Response, kind: Kind) -> Vec<String> {
    r.groups
        .iter()
        .filter(|g| g.kind == kind)
        .flat_map(|g| g.items.iter())
        .map(|c| c.title.clone())
        .collect()
}

#[test]
fn related_titles_reuse_only_specific_evidence_and_keep_the_original_edition() {
    let mut works = vec![
        work(
            1,
            "Origin",
            &[(21, "Cast"), (40, "Director")],
            &["wiretap", "cold case", "fight"],
            97,
        ),
        work(2, "Cast match", &[(21, "Cast")], &[], 89),
        work(3, "Another cast match", &[(21, "Cast")], &[], 91),
        work(4, "Different job", &[(21, "Director")], &[], 99),
        work(5, "Genre only", &[], &[], 89),
        work(6, "Broad", &[], &["fight"], 89),
        work(7, "Tape", &[], &["audio recording"], 80),
        work(8, "Cold", &[], &["cold case"], 81),
    ];
    let mut alternate = work(9, "Origin alternate", &[], &[], 92);
    alternate.identity = Some("movie:1".into());
    works.push(alternate);
    let graph = Catalog::build(works);
    let viewer = Viewer {
        related: Some((
            film(9),
            [1, 2, 2, 3, 4].map(|n| graph.ids[&film(n)]).to_vec(),
        )),
        ..Default::default()
    };
    let read = |viewer| graph.explore(Request::new(item(9)), viewer).unwrap();
    let mut page = read(&viewer);
    let row = std::mem::take(&mut page.related);
    assert_eq!(page, read(&Viewer::default()));
    let id = |n| row.iter().find(|t| t.open.media_id == film(n)).unwrap();
    assert_eq!(row.len(), 5);
    assert_eq!(
        id(2).reason.as_ref().unwrap().label,
        "Cast in both · Person 21"
    );
    assert!(id(4).reason.is_none());
    assert_eq!(
        id(7).reason.as_ref().unwrap().label,
        "Suggested theme · Listening for clues"
    );
    assert_eq!(id(8).reason.as_ref().unwrap().label, "Cold case");
    let labels = row[..3]
        .iter()
        .map(|t| &t.reason.as_ref().unwrap().label)
        .collect::<HashSet<_>>();
    assert_eq!(labels.len(), 3);
    for title in &row {
        if let Some(reason) = &title.reason {
            assert_eq!(reason.request.source, item(9));
            let next = graph
                .explore(reason.request.clone(), &Viewer::default())
                .unwrap();
            assert!(next.related.is_empty());
            assert!(
                next.groups
                    .iter()
                    .flat_map(|g| &g.items)
                    .any(|item| item.open.as_ref() == Some(&title.open))
            );
        }
    }
}

#[test]
fn a_repeated_director_can_give_way_to_another_shared_fact() {
    let graph = Catalog::build(vec![
        work(1, "Opening", &[(4, "Director"), (5, "Cast")], &[], 94),
        work(2, "First", &[(4, "Director"), (5, "Cast")], &[], 94),
        work(3, "Next", &[(4, "Director"), (5, "Cast")], &[], 94),
    ]);
    let page = graph
        .explore(
            Request::new(item(1)),
            &Viewer {
                related: Some((
                    film(1),
                    vec![graph.ids[&film(2)], graph.ids[&film(3)]],
                )),
                ..Default::default()
            },
        )
        .unwrap();
    assert_eq!(page.related.len(), 2);
    let first = page.related[0].reason.as_ref().unwrap();
    let next = page.related[1].reason.as_ref().unwrap();
    assert_eq!(first.label, "Director of both · Person 4");
    assert_eq!(first.request.topic.as_deref(), Some("person:4:Director"));
    assert_eq!(next.label, "Cast in both · Person 5");
    assert_eq!(next.request.topic.as_deref(), Some("person:5:Cast"));
}

#[test]
fn related_keeps_long_provider_lists_and_fills_short_ones_from_the_same_postings()
 {
    let mut works = (1..=19)
        .map(|n| work(n, &format!("Movie {n}"), &[], &[], 92))
        .collect::<Vec<_>>();
    works.extend(
        (20..=37).map(|n| {
            work(n, &format!("Show {n}"), &[(70, "Creator")], &[], 99)
        }),
    );
    let graph = Catalog::build(works);
    let viewer = Viewer {
        related: Some((
            film(1),
            (2..=19).map(|n| graph.ids[&film(n)]).collect(),
        )),
        ..Default::default()
    };
    let row = graph
        .explore(Request::new(item(1)), &viewer)
        .unwrap()
        .related;
    assert_eq!(
        row.iter().map(|t| t.open.media_id).collect::<Vec<_>>(),
        (2..=19).map(film).collect::<Vec<_>>()
    );
    assert!(row.iter().all(|t| t.reason.is_none()));
    let viewer = Viewer {
        related: Some((film(20), vec![])),
        ..Default::default()
    };
    let page = graph.explore(Request::new(item(20)), &viewer).unwrap();
    assert_eq!(page.related.len(), 10);
    assert!(
        page.related.iter().all(|t| t.reason.as_ref().unwrap().label
            == "Creator of both · Person 70")
    );
}

#[test]
fn bridges_require_independent_evidence_and_respect_constraints_on_the_result()
{
    let mut sources = corpus();
    let mut copy = work(55, "Another copy", &[], &[], 85);
    copy.identity = Some("movie:4".into());
    sources.push(copy);
    let graph = Catalog::build(sources);
    let mut viewer = Viewer::default();
    let mut r = Request::new(item(1));
    r.other = Some(item(2));
    let response = graph.explore(r.clone(), &viewer).unwrap();
    assert_eq!(
        suggestions(&response, Kind::Credits),
        ["Two sides", "Detour"]
    );
    assert_eq!(suggestions(&response, Kind::Similarity), ["Radio"]);
    assert_eq!(response.coverage.movies, 9);
    r.filters.other_directors = true;
    let response = graph.explore(r.clone(), &viewer).unwrap();
    assert_eq!(suggestions(&response, Kind::Credits), ["Detour"]);
    r.filters.other_directors = false;
    r.filters.max_minutes = Some(130);
    let response = graph.explore(r.clone(), &viewer).unwrap();
    assert_eq!(suggestions(&response, Kind::Credits), ["Detour"]);
    r.filters.hide_watched = true;
    viewer.watched.extend([film(55), film(1)]);
    let response = graph.explore(r.clone(), &viewer).unwrap();
    assert!(suggestions(&response, Kind::Credits).is_empty());
    assert_eq!(suggestions(&response, Kind::Similarity), ["Radio"]);
    r.filters.max_minutes = Some(85);
    let response = graph.explore(r, &viewer).unwrap();
    assert!(response.groups.is_empty());
    assert!(response.notice.unwrap().contains("No film"));
}

#[test]
fn shared_reason_is_a_separate_choice_and_a_theme_cannot_become_a_path() {
    let graph = Catalog::build(corpus());
    let mut r = Request::new(item(1));
    r.other = Some(item(6));
    let response = graph.explore(r.clone(), &Viewer::default()).unwrap();
    assert!(suggestions(&response, Kind::Shared).contains(&"Radio".into()));
    r.other = Some(item(5));
    r.view = View::Trace;
    assert!(
        graph
            .explore(r, &Viewer::default())
            .unwrap()
            .groups
            .is_empty()
    );
}

#[test]
fn paths_match_an_independent_all_pairs_oracle_and_allow_skipping_a_link() {
    let graph = Catalog::build(corpus());
    let viewer = Viewer::default();
    let mut nodes = graph.works.iter().map(Work::node).collect::<Vec<_>>();
    nodes.extend(graph.people.keys().copied().map(Node::Person));
    let n = nodes.len();
    let mut d = vec![vec![999usize; n]; n];
    for (i, node) in nodes.iter().enumerate() {
        d[i][i] = 0;
        if let Node::Work(id) = node {
            for c in &graph.works[graph.ids[id]].credits {
                let j = nodes
                    .iter()
                    .position(|p| *p == Node::Person(c.person))
                    .unwrap();
                d[i][j] = 1;
                d[j][i] = 1;
            }
        }
    }
    for k in 0..n {
        for i in 0..n {
            for j in 0..n {
                d[i][j] = d[i][j].min(d[i][k] + d[k][j]);
            }
        }
    }
    for (i, &start) in nodes.iter().enumerate() {
        for (j, &end) in nodes.iter().enumerate().skip(i + 1) {
            let mut r = Request::new(start);
            r.other = Some(end);
            r.view = View::Trace;
            let response = graph.explore(r, &viewer).unwrap();
            let distance =
                response.groups.first().map_or(999, |g| g.items.len() - 1);
            assert_eq!(distance, d[i][j], "{start:?} to {end:?}");
        }
    }
    let mut r = Request::new(item(1));
    r.other = Some(item(2));
    r.view = View::Trace;
    let first = graph.explore(r, &viewer).unwrap();
    let link = &first.groups[0].items[2];
    let omit = link
        .actions
        .iter()
        .find(|a| !a.request.omit.is_empty())
        .unwrap();
    let alternate = graph.explore(omit.request.clone(), &viewer).unwrap();
    assert_eq!(alternate.groups[0].items.len(), 5);
    assert_ne!(link.title, alternate.groups[0].items[2].title);
}

#[test]
fn rerouting_replaces_example_credits_and_preserves_a_job_change() {
    let graph = Catalog::build(vec![
        work(
            1,
            "A skipped title",
            &[(1, "Cast"), (2, "Director")],
            &[],
            90,
        ),
        work(2, "Left", &[(1, "Cast"), (3, "Director")], &[], 92),
        work(3, "Right", &[(3, "Cast"), (2, "Director")], &[], 97),
    ]);
    let viewer = Viewer::default();
    let mut r = step(&Request::new(Node::Person(1)), View::Trace);
    r.other = Some(Node::Person(2));
    r.filters.first_role = Some("Cast".into());
    r.filters.second_role = Some("Director".into());
    let first = graph.explore(r, &viewer).unwrap();
    assert_eq!(first.detail, "Person 1 → A skipped title → Person 2");
    let skip = first.groups[0].items[1]
        .actions
        .iter()
        .find(|a| !a.request.omit.is_empty())
        .unwrap();
    let alternate = graph.explore(skip.request.clone(), &viewer).unwrap();
    assert_eq!(
        alternate.detail,
        "Person 1 → Left → Person 3 → Right → Person 2"
    );
    let cards = &alternate.groups[0].items;
    assert_eq!(cards[0].subtitle, "Cast");
    assert_eq!(cards[1].reasons, ["Person 1 · Cast", "Person 3 · Director"]);
    assert_eq!(cards[2].subtitle, "Director → Cast");
    assert_eq!(cards[3].reasons, ["Person 3 · Cast", "Person 2 · Director"]);
    assert_eq!(cards[4].subtitle, "Director");
    assert!(
        !serde_json::to_string(&alternate)
            .unwrap()
            .contains("A skipped title")
    );
    let mut together = Request::new(item(2));
    together.other = Some(item(3));
    let shared = graph.explore(together, &viewer).unwrap();
    let people = shared
        .groups
        .iter()
        .find(|g| g.title == "People in common")
        .unwrap();
    assert!(people.items[0].subtitle.is_empty());
    assert_eq!(people.items[0].reasons, ["Left · Director", "Right · Cast"]);
    assert_eq!(
        people.items[0].evidence[0].facts,
        [
            Fact {
                label: "Left".into(),
                value: "Director".into()
            },
            Fact {
                label: "Right".into(),
                value: "Cast".into()
            },
        ]
    );
    assert_eq!(cards[1].evidence[0].facts[1].label, "Director");
    assert_eq!(cards[3].evidence[0].facts[0].label, "Cast");

    // Pairing a person and a title goes straight to a trace. Its single
    // restore action should work even after changing a role.
    let mut mixed = Request::new(Node::Person(1));
    mixed.other = Some(item(3));
    mixed.omit.push(item(1));
    let trace = graph.explore(mixed, &viewer).unwrap();
    assert!(
        trace
            .actions
            .iter()
            .all(|a| a.label != "Include starting work")
    );
    let roles = trace
        .actions
        .iter()
        .find(|a| a.label.ends_with("Any role"))
        .unwrap();
    let choices = graph.explore(roles.request.clone(), &viewer).unwrap();
    let cast = choices.groups[0]
        .actions
        .iter()
        .find(|a| a.label == "Cast")
        .unwrap();
    let narrowed = graph.explore(cast.request.clone(), &viewer).unwrap();
    assert_eq!(narrowed.detail, "Person 1 → Left → Person 3 → Right");
    assert!(
        !serde_json::to_string(&narrowed)
            .unwrap()
            .contains("A skipped title")
    );
    let restore = narrowed
        .actions
        .iter()
        .find(|a| a.label == "Restore skipped links")
        .unwrap();
    assert!(restore.request.omit.is_empty());
}

#[test]
fn guest_and_cast_must_share_the_same_episode() {
    let mut series = work(20, "Series", &[(1, "Cast"), (2, "Cast")], &[], 0);
    series.link.media_id = MediaID::Series(SeriesID(Uuid::from_u128(20)));
    let episode = |n, credits: &[(i64, &str)]| {
        let mut e = work(n, &format!("Episode {n}"), credits, &[], 45);
        e.link.media_id = MediaID::Episode(EpisodeID(Uuid::from_u128(n)));
        e
    };
    let mut r = Request::new(Node::Person(1));
    r.other = Some(Node::Person(2));
    r.filters.first_role = Some("Cast".into());
    let graph = Catalog::build(vec![
        series,
        episode(1, &[(1, "Cast")]),
        episode(2, &[(2, "Cast")]),
    ]);
    let viewer = Viewer::default();
    let direct = graph.explore(r.clone(), &viewer).unwrap();
    assert_eq!(direct.groups.len(), 1);
    assert_eq!(direct.groups[0].title, "On the same series");
    let trace = step(&r, View::Trace);
    assert!(
        graph
            .explore(trace.clone(), &viewer)
            .unwrap()
            .groups
            .is_empty()
    );
    let graph =
        Catalog::build(vec![episode(3, &[(1, "Guest cast"), (2, "Cast")])]);
    let path = graph.explore(trace, &viewer).unwrap();
    assert_eq!(path.groups[0].items.len(), 3);
    assert!(path.groups[0].items[1].reasons[0].contains("Guest cast"));
    r.filters.first_role = Some("Director".into());
    assert!(graph.explore(r, &viewer).unwrap().groups.is_empty());
}

#[test]
fn selectable_jobs_find_other_films_and_can_be_changed() {
    let graph = Catalog::build(vec![
        work(1, "A", &[(1, "Cast"), (2, "Director")], &[], 90),
        work(2, "B", &[(1, "Cast"), (2, "Director")], &[], 90),
        work(3, "C", &[(2, "Cast"), (1, "Director")], &[], 90),
    ]);
    let viewer = Viewer::default();
    let get = |req: &Request| graph.explore(req.clone(), &viewer).unwrap();
    let credits = get(&step(&Request::new(item(1)), View::Credits));
    let actor = credits.groups[0]
        .items
        .iter()
        .find(|i| i.subtitle == "Cast")
        .unwrap();
    let second = get(&actor.actions[0].request);
    let request = &second.groups[0].items[0].actions[0].request;
    let shared = get(request);
    assert_eq!(suggestions(&shared, Kind::Credits), ["B"]);
    let restore = shared
        .actions
        .iter()
        .find(|a| a.label == "Include starting work")
        .unwrap();
    assert_eq!(
        suggestions(&get(&restore.request), Kind::Credits),
        ["A", "B"]
    );
    let mut reversed = request.clone();
    std::mem::swap(
        &mut reversed.filters.first_role,
        &mut reversed.filters.second_role,
    );
    assert_eq!(suggestions(&get(&reversed), Kind::Credits), ["C"]);
}

#[test]
fn pattern_uses_multiple_works_and_keeps_a_cross_genre_departure() {
    let mut sources = corpus();
    sources[0].keywords.push("audio recording".into());
    sources[6].genres = vec!["Thriller".into()];
    let graph = Catalog::build(sources);
    let viewer = Viewer {
        shelf: Some(("A shelf".into(), vec![film(1), film(5), film(2)])),
        ..Default::default()
    };
    let mut r = Request::new(Node::Collection(Uuid::nil()));
    r.filters.outside_genres = true;
    let result = graph.explore(r.clone(), &viewer).unwrap();
    let g = &result.groups[0];
    assert_eq!(g.title, "Listening for clues");
    assert!(g.detail.starts_with("2 of 3 here · 1 of 6 elsewhere"));
    assert!(g.detail.contains("Radio") && g.detail.contains("Signal"));
    assert_eq!(g.items[0].title, "Outside");
    assert_eq!(g.shared[0].scope, "Shared with titles in this collection");
    assert_eq!(g.shared[0].facts[0].label, "Suggested theme");
    let mut viewer = viewer;
    viewer
        .following
        .insert(g.interest.as_ref().unwrap().topic.clone());
    let following = graph.explore(step(&r, View::Following), &viewer).unwrap();
    assert!(!following.groups[0].interest.as_ref().unwrap().follow);
    assert_eq!(following.groups[0].shared[0].scope, "Saved connection");
    assert_eq!(following.groups[0].shared[0].facts, g.shared[0].facts);
    let more = graph
        .explore(following.groups[0].actions[0].request.clone(), &viewer)
        .unwrap();
    assert_eq!(more.groups[0].items[0].title, "Outside");
}

#[test]
fn stable_results_and_fail_closed_on_stale_and_oversized_queries() {
    let mut rows = corpus();
    rows.reverse();
    let graph = Catalog::build(rows);
    let viewer = Viewer::default();
    let mut r = Request::new(item(1));
    assert_eq!(
        graph.explore(r.clone(), &viewer).unwrap(),
        Catalog::build(corpus())
            .explore(r.clone(), &viewer)
            .unwrap()
    );
    r.other = Some(item(100));
    assert!(matches!(
        graph.explore(r.clone(), &viewer),
        Err(MediaError::NotFound(_))
    ));
    r.omit = vec![item(7); 9];
    assert!(matches!(
        graph.explore(r, &viewer),
        Err(MediaError::InvalidMedia(_))
    ));
}

#[test]
fn reordering_subjects_keeps_the_same_groups_actions_and_titles() {
    let rows = || {
        let tags = ["Mirror maze", "Eclipse", "Birdwatching", "Sea voyage"];
        let mut result = vec![work(1, "A beginning", &[], &tags, 95)];
        for (i, tag) in tags.into_iter().enumerate() {
            result.push(work(i as u128 + 2, tag, &[], &[tag], 92));
        }
        result
    };
    let page = |input| {
        Catalog::build(input)
            .explore(Request::new(item(1)), &Viewer::default())
            .unwrap()
    };
    let mut reordered = rows();
    reordered[0].keywords.reverse();
    let expected = page(rows());
    assert_eq!(expected.groups.len(), 3);
    assert_eq!(page(reordered), expected);
}

#[test]
fn an_actor_with_two_parts_keeps_the_best_billing_in_either_order() {
    let viewer = Viewer::default();
    let mut query = Request::new(item(1));
    query.other = Some(item(2));
    for (first, second) in [(1, 34), (34, 1)] {
        let mut left = work(1, "Left", &[(8, "Cast")], &[], 95);
        left.credits[0].3 = Some(first);
        left.credits
            .push((8, "Person 8".into(), "Cast".into(), Some(second)));
        let graph = Catalog::build(vec![
            left,
            work(2, "Right", &[(9, "Director")], &[], 94),
            work(3, "Both", &[(8, "Cast"), (9, "Director")], &[], 97),
        ]);
        let actual = graph.explore(query.clone(), &viewer).unwrap();
        assert_eq!(suggestions(&actual, Kind::Credits), ["Both"]);
        assert_eq!(graph.people[&8].works.len(), 2);
        let page = graph
            .explore(step(&Request::new(item(1)), View::Credits), &viewer)
            .unwrap();
        assert_eq!(page.groups[0].items.len(), 1);
        assert_eq!(page.groups[0].items[0].subtitle, "Cast");
    }
}

#[test]
fn changing_a_destination_does_not_offer_an_excluded_person() {
    let graph = Catalog::build(vec![
        work(1, "First", &[(1, "Director"), (2, "Cast")], &[], 100),
        work(
            2,
            "Second",
            &[(1, "Director"), (3, "Cast"), (2, "Writer")],
            &[],
            98,
        ),
        work(3, "Third", &[(2, "Cast"), (3, "Cast")], &[], 99),
        work(4, "Encore", &[(2, "Cast")], &[], 90),
    ]);
    let viewer = Viewer::default();
    let read = |req: &Request| graph.explore(req.clone(), &viewer).unwrap();
    let pick = |page: &Response, label: &str| {
        page.actions
            .iter()
            .find(|a| a.label == label)
            .unwrap()
            .request
            .clone()
    };
    let skip = |page: &Response, name: &str| {
        let step = page.groups[0]
            .items
            .iter()
            .find(|i| i.title == name)
            .unwrap();
        step.actions
            .iter()
            .find(|a| a.label == "Find a path without this")
            .unwrap()
            .request
            .clone()
    };
    let mut query = Request::new(item(1));
    query.other = Some(Node::Person(3));
    let alternate = read(&skip(&read(&query), "Second"));
    let exhausted = read(&skip(&alternate, "Person 2"));
    assert!(exhausted.groups.is_empty());
    let mut choose = pick(&exhausted, "Change second choice");
    let options = read(&choose);
    let third = options.groups[0]
        .items
        .iter()
        .find(|c| c.title == "Third")
        .unwrap();
    let pair = read(&third.actions[0].request);
    // Person 2 is the only common credit on First, Third and Encore.
    assert!(pair.groups.is_empty());
    let reset = pick(&pair, "Restore skipped links");
    assert!(reset.omit.is_empty());
    assert_eq!(suggestions(&read(&reset), Kind::Shared), ["Encore"]);
    choose.text = "Person".into();
    let people = read(&choose);
    let options = &people.groups[0].items;
    assert_eq!(options.len(), 2);
    for card in options {
        assert_ne!(card.title, "Person 2");
        assert!(!card.subtitle.contains("Second"));
        for action in &card.actions {
            read(&action.request);
        }
    }
}

#[test]
fn a_path_beyond_the_depth_limit_is_reported_as_incomplete() {
    let graph = Catalog::build(
        (1..=7)
            .map(|n| {
                work(
                    n as u128,
                    "Leg",
                    &[(n, "Cast"), (n + 1, "Director")],
                    &[],
                    90,
                )
            })
            .collect(),
    );
    let mut request = step(&Request::new(Node::Person(1)), View::Trace);
    request.other = Some(Node::Person(7));
    let page = graph.explore(request.clone(), &Viewer::default()).unwrap();
    assert_eq!(page.groups[0].items.len(), 13);
    request.other = Some(Node::Person(8));
    let page = graph.explore(request, &Viewer::default()).unwrap();
    assert!(page.groups.is_empty());
    assert!(page.notice.unwrap().contains("limit"));
}

#[test]
fn a_subject_pair_emerges_from_the_catalog_without_a_preset_theme() {
    let mut works = vec![
        work(1, "A", &[], &["alpine rescue", "lost letter"], 92),
        work(2, "B", &[], &["lost letter", "alpine rescue"], 103),
        work(3, "C", &[], &["lost letter", "alpine rescue"], 94),
        work(4, "Just a rescue", &[], &["alpine rescue"], 102),
        work(5, "Just a letter", &[], &["lost letter"], 89),
    ];
    works.extend((6..=20).map(|i| work(i, "Another", &[], &[], 96)));
    let graph = Catalog::build(works);
    let viewer = Viewer::default();
    let page = graph.explore(Request::new(item(1)), &viewer).unwrap();
    let pair = &page.groups[0];
    assert_eq!(pair.kind, Kind::Similarity);
    assert_eq!(pair.title, "Alpine rescue + Lost letter");
    assert_eq!(pair.items.len(), 2);
    let keep = pair
        .actions
        .iter()
        .find(|a| a.label == "Keep Lost letter")
        .unwrap();
    let more = graph.explore(keep.request.clone(), &viewer).unwrap();
    let movies = suggestions(&more, Kind::Similarity);
    assert!(movies.iter().any(|title| title == "Just a letter"));
    assert!(!movies.iter().any(|title| title == "Just a rescue"));
}

#[test]
fn a_broad_subject_needs_another_clue_on_the_same_side() {
    let graph = Catalog::build(vec![
        work(
            1,
            "The Inquiry",
            &[],
            &["an investigation", "revenge", "investigation"],
            95,
        ),
        work(2, "The Stage", &[(7, "Cast")], &[], 80),
        work(
            3,
            "Just one clue",
            &[(7, "Cast")],
            &["an investigation", "investigation"],
            99,
        ),
        work(
            5,
            "Still too little",
            &[(7, "Cast")],
            &["investigation"],
            93,
        ),
        work(
            4,
            "Two clues",
            &[(7, "Cast")],
            &["an investigation", "revenge"],
            92,
        ),
    ]);
    let viewer = Viewer::default();
    let mut q = Request::new(item(1));
    q.other = Some(item(2));
    let results = graph.explore(q.clone(), &viewer).unwrap();
    assert_eq!(suggestions(&results, Kind::Similarity), ["Two clues"]);
    let card = &results.groups[0].items[0];
    assert_eq!(
        card.reasons,
        [
            "The Inquiry · An investigation + Revenge",
            "The Stage · Person 7 · Cast"
        ]
    );
    let keep = card
        .actions
        .iter()
        .find(|a| a.label == "An investigation + Revenge")
        .unwrap();
    let matches = graph.explore(keep.request.clone(), &viewer).unwrap();
    assert_eq!(suggestions(&matches, Kind::Similarity), ["Two clues"]);
    let topic = matches.groups[0].interest.as_ref().unwrap();
    assert_eq!(Some(&topic.topic), keep.request.topic.as_ref());
    q.source = item(2);
    q.other = Some(item(1));
    let reverse = graph.explore(q, &viewer).unwrap();
    assert_eq!(suggestions(&reverse, Kind::Similarity), ["Two clues"]);
    assert_eq!(reverse.groups[0].items[0].reasons[1], card.reasons[0]);
}

#[test]
fn common_ground_cannot_supply_a_missing_side_or_recommend_from_one_vague_tag()
{
    let graph = Catalog::build(vec![
        work(1, "Left", &[], &["family", "revenge", "investigation"], 90),
        work(2, "Right", &[], &["family", "revenge", "coral reef"], 90),
        work(
            3,
            "One shared",
            &[],
            &["family", "investigation", "coral reef"],
            90,
        ),
        work(4, "Two shared", &[], &["family", "revenge"], 90),
    ]);
    let mut q = Request::new(item(1));
    q.other = Some(item(2));
    let page = graph.explore(q, &Viewer::default()).unwrap();
    assert!(suggestions(&page, Kind::Similarity).is_empty());
    assert_eq!(suggestions(&page, Kind::Shared), ["Two shared"]);
    assert_eq!(page.groups[0].items[0].reasons, ["Family + Revenge"]);
}

#[test]
fn the_same_keyword_can_be_broad_in_one_catalog_and_distinctive_in_another() {
    let mut q = Request::new(item(1));
    q.other = Some(item(2));
    for total in [6, 20] {
        let mut rows = vec![
            work(1, "Left", &[], &["shipbuilding"], 90),
            work(2, "Right", &[], &["coral reef"], 90),
            work(3, "Shipyard", &[], &["shipbuilding", "coral reef"], 90),
        ];
        for n in 4..=total {
            let tag = if n <= 6 { "shipbuilding" } else { "elsewhere" };
            rows.push(work(n, "Other", &[], &[tag], 90));
        }
        let page = Catalog::build(rows)
            .explore(q.clone(), &Viewer::default())
            .unwrap();
        let results = suggestions(&page, Kind::Similarity);
        if total == 6 {
            assert!(results.is_empty());
        } else {
            assert_eq!(results, ["Shipyard"]);
        }
    }
}

#[test]
fn a_keyword_and_its_identical_theme_count_once_but_both_saved_keys_resolve() {
    let graph = Catalog::build(vec![
        work(1, "Source", &[], &["first contact"], 90),
        work(2, "Other", &[], &["first contact"], 90),
        work(3, "Third", &[], &["first contact"], 90),
        work(4, "Fourth", &[], &["first contact"], 90),
    ]);
    let viewer = Viewer::default();
    let page = graph.explore(Request::new(item(1)), &viewer).unwrap();
    let groups = page
        .groups
        .iter()
        .filter(|g| g.title == "First contact")
        .collect::<Vec<_>>();
    assert_eq!(groups.len(), 1);
    for c in &groups[0].items {
        assert!(c.reasons.iter().all(|r| !r.contains("First contact")));
    }
    for key in ["keyword:first contact", "motif:first contact"] {
        let mut q = Request::new(item(1));
        q.topic = Some(key.into());
        let results = graph.explore(q, &viewer).unwrap();
        assert_eq!(results.groups[0].items.len(), 3);
        assert_eq!(results.groups[0].interest.as_ref().unwrap().topic, key);
    }
}

#[test]
fn broad_similarity_alone_is_never_a_two_film_choice() {
    let graph = Catalog::build(vec![
        work(1, "First", &[], &[], 93),
        work(2, "Second", &[], &[], 89),
        work(3, "Unrelated", &[], &[], 88),
    ]);
    let mut r = Request::new(item(1));
    r.other = Some(item(2));
    let result = graph.explore(r, &Viewer::default()).unwrap();
    assert!(result.groups.is_empty());
}

#[test]
fn a_selected_credit_is_distinct_from_other_links_to_each_title() {
    let mut rows = vec![
        work(
            1,
            "Origin · Part I",
            &[(1, "Director"), (2, "Cast"), (3, "Writer")],
            &[],
            90,
        ),
        work(
            2,
            "First",
            &[(1, "Director"), (2, "Cast"), (3, "Writer")],
            &[],
            90,
        ),
        work(
            3,
            "Second",
            &[(1, "Director"), (2, "Cast"), (4, "Writer")],
            &[],
            110,
        ),
        work(4, "Other", &[], &[], 90),
    ];
    // Two different writers have the same display name. A name that
    // contains UI separators is still one name.
    for row in &mut rows {
        for (id, name, ..) in &mut row.credits {
            *name = match *id {
                1 => "A. Lee · Jr. + Co.".into(),
                2 => "Robin".into(),
                _ => "Alex".into(),
            };
        }
    }
    let graph = Catalog::build(rows);
    let viewer = Viewer::default();
    let mut q = Request::new(item(1));
    q.topic = Some("person:1:Director".into());
    let page = graph.explore(q.clone(), &viewer).unwrap();
    let group = &page.groups[0];
    assert_eq!(group.items.len(), 2);
    assert_eq!(page.title, "Matching titles");
    assert!(group.title.contains("A. Lee · Jr. + Co."));
    assert_eq!(group.shared.len(), 2);
    assert_eq!(
        group.shared[0].scope,
        "Shared by Origin · Part I and both matches"
    );
    assert_eq!(
        group.shared[0].facts,
        [Fact {
            label: "Director".into(),
            value: "A. Lee · Jr. + Co.".into()
        }]
    );
    assert_eq!(
        group.shared[1].facts,
        [Fact {
            label: "Cast".into(),
            value: "Robin".into()
        }]
    );
    let first = group.items.iter().find(|c| c.title == "First").unwrap();
    let second = group.items.iter().find(|c| c.title == "Second").unwrap();
    assert_eq!(first.evidence[0].scope, "Also with Origin · Part I");
    assert_eq!(
        first.evidence[0].facts[0],
        Fact {
            label: "Writer".into(),
            value: "Alex".into()
        }
    );
    assert!(second.evidence.is_empty());
    assert!(
        !serde_json::to_string(&second.evidence)
            .unwrap()
            .contains("Alex")
    );
    assert!(
        !serde_json::to_string(&first.evidence)
            .unwrap()
            .contains("Robin")
    );
    q.filters.max_minutes = Some(100);
    let one = graph.explore(q.clone(), &viewer).unwrap();
    assert_eq!(one.groups[0].shared.len(), 1);
    assert_eq!(one.groups[0].shared[0].scope, "Shared with Origin · Part I");
    assert!(
        one.groups[0].items[0].evidence[0]
            .facts
            .iter()
            .any(|f| f.value == "Robin")
    );
    q.source = item(4);
    let saved = graph.explore(q, &viewer).unwrap();
    assert_eq!(saved.groups[0].shared[0].scope, "In both matches");
    assert!(
        saved.groups[0]
            .shared
            .iter()
            .all(|b| !b.scope.contains("Other"))
    );
}

#[test]
fn the_two_sides_of_a_pick_cannot_be_confused_with_all_three_titles() {
    let rows = vec![
        work(1, "Twin", &[(1, "Director"), (3, "Editor")], &[], 90),
        work(2, "Twin", &[(2, "Cast"), (3, "Editor")], &[], 90),
        work(3, "Bridge", &[(1, "Director"), (2, "Cast")], &[], 90),
        work(4, "Together", &[(3, "Editor")], &[], 90),
    ];
    let graph = Catalog::build(rows);
    let viewer = Viewer::default();
    let mut q = Request::new(item(1));
    q.other = Some(item(2));
    let page = graph.explore(q, &viewer).unwrap();
    let card = |s: &str| {
        page.groups
            .iter()
            .flat_map(|g| &g.items)
            .find(|c| c.title == s)
            .unwrap()
    };
    let bridge = card("Bridge");
    assert_eq!(bridge.evidence.len(), 2);
    assert_eq!(bridge.evidence[0].scope, "With Twin (first pick)");
    assert_eq!(bridge.evidence[1].scope, "With Twin (second pick)");
    assert_eq!(bridge.evidence[0].facts[0].label, "Director");
    assert_eq!(bridge.evidence[1].facts[0].label, "Cast");
    let joint = card("Together");
    assert_eq!(joint.evidence[0].scope, "Shared by all three titles");
    assert_eq!(joint.evidence[0].facts[0].label, "Editor");
    let keep = bridge
        .actions
        .iter()
        .find(|a| a.request.topic.as_deref() == Some("person:1:Director"))
        .unwrap();
    let kept = graph.explore(keep.request.clone(), &viewer).unwrap();
    assert_eq!(
        kept.groups[0].shared[0].scope,
        "Shared with Twin (first pick)"
    );
    assert!(
        kept.groups[0].items[0]
            .evidence
            .iter()
            .any(|b| b.scope == "Also with Twin (second pick)")
    );
}

#[test]
fn a_second_job_belongs_only_to_the_film_where_it_was_credited() {
    let mut works = vec![
        work(
            1,
            "First",
            &[(1, "Cast"), (1, "Director"), (2, "Writer")],
            &[],
            101,
        ),
        work(2, "Second", &[(1, "Cast"), (2, "Director")], &[], 98),
    ];
    for w in &mut works {
        for (_, name, ..) in &mut w.credits {
            *name = "Robin".into();
        }
    }
    let graph = Catalog::build(works);
    let viewer = Viewer::default();
    let mut request = Request::new(Node::Person(1));
    request.other = Some(Node::Person(2));
    let page = graph.explore(request.clone(), &viewer).unwrap();
    let g = &page.groups[0];
    assert_eq!(g.shared[0].scope, "Credited on both titles");
    assert_eq!(
        g.shared[0].facts,
        [
            Fact {
                label: "Cast".into(),
                value: "Robin (first pick)".into()
            },
            Fact {
                label: "Role varies".into(),
                value: "Robin (second pick)".into()
            },
        ]
    );
    let first = g.items.iter().find(|i| i.title == "First").unwrap();
    assert_eq!(
        first.evidence[0].facts,
        [
            Fact {
                label: "Director".into(),
                value: "Robin (first pick)".into()
            },
            Fact {
                label: "Writer".into(),
                value: "Robin (second pick)".into()
            },
        ]
    );
    let second = g.items.iter().find(|i| i.title == "Second").unwrap();
    assert_eq!(
        second.evidence[0].facts,
        [Fact {
            label: "Director".into(),
            value: "Robin (second pick)".into()
        },]
    );
    assert!(first.reasons[0].contains("Cast"));
    request.filters.first_role = Some("Cast".into());
    let scoped = graph.explore(request, &viewer).unwrap();
    assert!(
        scoped.groups[0]
            .items
            .iter()
            .all(|c| c.evidence[0].facts.len() == 1)
    );
}

#[test]
fn repeated_collaborations_name_the_roles_once_per_page() {
    let graph = Catalog::build(
        (1..=17)
            .map(|i| {
                work(
                    i,
                    &format!("Film {i:02}"),
                    &[(1, "Cast"), (2, "Director")],
                    &[],
                    90,
                )
            })
            .collect(),
    );
    let mut q = Request::new(Node::Person(1));
    q.other = Some(Node::Person(2));
    let first = graph.explore(q.clone(), &Viewer::default()).unwrap();
    let g = &first.groups[0];
    assert_eq!(g.items.len(), PAGE);
    assert_eq!(
        g.shared[0].scope,
        format!("Credited on all {PAGE} titles here")
    );
    assert_eq!(g.shared[0].facts[1].label, "Director");
    assert!(
        g.items
            .iter()
            .all(|c| c.evidence.is_empty() && c.reasons.len() == 2)
    );
    q.page = 1;
    let last = graph.explore(q, &Viewer::default()).unwrap();
    let g = &last.groups[0];
    assert_eq!(g.items.len(), 1);
    assert!(g.shared.is_empty());
    assert_eq!(g.items[0].evidence[0].facts[0].label, "Cast");
    assert_eq!(g.items[0].evidence[0].facts[1].label, "Director");
}

#[test]
fn a_kept_link_distinguishes_the_other_pick_from_both_picks() {
    let graph = Catalog::build(vec![
        work(1, "First", &[(1, "Director"), (3, "Editor")], &[], 92),
        work(2, "Second", &[(2, "Cast"), (3, "Editor")], &[], 99),
        work(
            3,
            "One match",
            &[(1, "Director"), (2, "Cast"), (3, "Editor")],
            &[],
            102,
        ),
        work(
            4,
            "Another match",
            &[(1, "Director"), (2, "Cast"), (3, "Editor")],
            &[],
            112,
        ),
    ]);
    let mut q = Request::new(item(1));
    q.other = Some(item(2));
    q.topic = Some("person:1:Director".into());
    let page = graph.explore(q, &Viewer::default()).unwrap();
    let group = &page.groups[0];
    assert_eq!(group.shared[0].scope, "Shared by First and both matches");
    assert!(
        group
            .shared
            .iter()
            .any(|b| b.scope == "Also in Second and every match here"
                && b.facts[0].label == "Cast")
    );
    assert!(
        group
            .shared
            .iter()
            .any(|b| b.scope == "Also in both picks and every match here"
                && b.facts[0].label == "Editor")
    );
    assert!(
        group
            .items
            .iter()
            .all(|c| c.evidence.is_empty() && !c.reasons.is_empty())
    );
}

#[test]
fn connection_evidence_is_optional_on_older_pages() {
    let graph = Catalog::build(team_fixture());
    let page = graph
        .explore(Request::new(item(1)), &Viewer::default())
        .unwrap();
    let mut old = serde_json::to_value(&page).unwrap();
    for g in old["groups"].as_array_mut().unwrap() {
        g.as_object_mut().unwrap().remove("shared");
        for card in g["items"].as_array_mut().unwrap() {
            card.as_object_mut().unwrap().remove("evidence");
        }
    }
    let decoded: Response = serde_json::from_value(old.clone()).unwrap();
    assert!(decoded.groups.iter().all(|g| g.shared.is_empty()
        && g.items.iter().all(|c| c.evidence.is_empty())));
    assert_eq!(serde_json::to_value(decoded).unwrap(), old);
}

fn team_fixture() -> Vec<Source> {
    let mut works = vec![
        work(1, "First", &[(1, "Director"), (2, "Cast")], &[], 92),
        work(2, "Second", &[(1, "Director"), (2, "Cast")], &[], 103),
        work(3, "Third", &[(1, "Director"), (2, "Cast")], &[], 94),
        work(4, "Solo", &[(1, "Director")], &[], 102),
        work(5, "A different team", &[(2, "Cast")], &[], 89),
    ];
    works.extend(
        (6..=20).map(|i| work(i, &format!("Another {i}"), &[], &[], 96)),
    );
    works
}

#[test]
fn a_recurring_pair_is_selectable_skippable_and_resolves_after_a_rescan() {
    let graph = Catalog::build(team_fixture());
    let r = Request::new(item(1));
    let mut viewer = Viewer::default();
    let display = graph.explore(r.clone(), &viewer).unwrap();
    let pair = &display.groups[0];
    assert!(pair.detail.starts_with("Recurring team"));
    assert_eq!(pair.items.len(), 2);
    assert_eq!(
        pair.shared[0].facts,
        [
            Fact {
                label: "Director".into(),
                value: "Person 1".into()
            },
            Fact {
                label: "Cast".into(),
                value: "Person 2".into()
            },
        ]
    );
    let key = pair.interest.as_ref().unwrap().topic.clone();
    let skip = pair
        .actions
        .iter()
        .find(|a| a.label == "Skip this reason")
        .unwrap();
    let single = graph.explore(skip.request.clone(), &viewer).unwrap();
    let titles = suggestions(&single, Kind::Credits);
    assert!(!titles.iter().any(|t| t == "Second" || t == "Third"));
    assert!(titles.iter().any(|t| t == "Solo"));
    let only = pair
        .actions
        .iter()
        .find(|a| a.label.contains("Director"))
        .unwrap();
    let matches = graph.explore(only.request.clone(), &viewer).unwrap();
    assert_eq!(suggestions(&matches, Kind::Credits).len(), 3);
    viewer.following.insert(key);
    let mut next = team_fixture();
    next.push(work(
        21,
        "Just in",
        &[(1, "Director"), (2, "Cast")],
        &[],
        97,
    ));
    next.reverse();
    let new = Catalog::build(next);
    let followed = new.explore(step(&r, View::Following), &viewer).unwrap();
    let more = new
        .explore(followed.groups[0].actions[0].request.clone(), &viewer)
        .unwrap();
    assert!(
        suggestions(&more, Kind::Credits)
            .iter()
            .any(|t| t == "Just in")
    );
    assert!(new.pattern("pair:1:é").is_none());
    assert!(new.pattern("pair:18446744073709551615:bad").is_none());
}

#[test]
fn franchise_runs_do_not_masquerade_as_teams_and_episodes_do_not_pad_frequency()
{
    let mut rows = team_fixture();
    for row in &mut rows[..3] {
        row.franchise = Some("collection:1".into());
    }
    let mut r = Request::new(item(1));
    let viewer = Viewer::default();
    let graph = Catalog::build(rows);
    let response = graph.explore(r.clone(), &viewer).unwrap();
    assert!(
        !response
            .groups
            .iter()
            .any(|g| g.detail.starts_with("Recurring team"))
    );
    r.filters.other_franchises = true;
    let response = graph.explore(r, &viewer).unwrap();
    let titles = suggestions(&response, Kind::Credits);
    assert!(titles.iter().any(|t| t == "Solo"));
    assert!(!titles.iter().any(|t| t == "Second" || t == "Third"));

    let mut rows = team_fixture();
    let viewer = Viewer {
        shelf: Some(("Pair".into(), vec![film(1), film(2)])),
        ..Viewer::default()
    };
    let req = Request::new(Node::Collection(Uuid::from_u128(82)));
    let initial = Catalog::build(team_fixture())
        .explore(req.clone(), &viewer)
        .unwrap();
    assert!(
        initial.groups[0]
            .detail
            .contains("2 of 2 here · 1 of 18 elsewhere")
    );
    for n in 100..400 {
        let mut ep = work(n, "An episode", &[(2, "Cast")], &[], 43);
        ep.link.media_id = MediaID::Episode(EpisodeID(Uuid::from_u128(n)));
        rows.push(ep);
    }
    let updated = Catalog::build(rows).explore(req, &viewer).unwrap();
    assert_eq!(initial.groups, updated.groups);
    assert_eq!(updated.coverage.episodes_with_credits, 300);
}

#[test]
fn a_credit_can_bridge_to_a_subject_and_its_reason_survives_swapping_sides() {
    let graph = Catalog::build(vec![
        work(1, "Window", &[(1, "Cast")], &[], 90),
        work(2, "Key", &[], &["lost luggage"], 90),
        work(3, "Somewhere", &[(1, "Cast")], &["lost luggage"], 103),
        work(4, "Anywhere", &[(1, "Cast")], &[], 110),
    ]);
    let mut r = Request::new(item(1));
    r.other = Some(item(2));
    for _ in 0..2 {
        let page = graph.explore(r.clone(), &Viewer::default()).unwrap();
        assert_eq!(suggestions(&page, Kind::Similarity), ["Somewhere"]);
        let reasons = &page.groups[0].items[0].reasons;
        assert!(reasons.iter().any(|s| s == "Window · Person 1 · Cast"));
        assert!(reasons.iter().any(|s| s == "Key · Lost luggage"));
        let start = r.source;
        r.source = r.other.unwrap();
        r.other = Some(start);
    }
}

#[test]
fn one_person_in_two_roles_cannot_supply_both_sides_but_a_second_person_can() {
    let graph = Catalog::build(vec![
        work(1, "First", &[(1, "Director"), (2, "Editor")], &[], 90),
        work(2, "Second", &[(1, "Cast")], &[], 90),
        work(3, "One person", &[(1, "Director"), (1, "Cast")], &[], 90),
        work(
            4,
            "Two people",
            &[(1, "Director"), (1, "Cast"), (2, "Editor")],
            &[],
            90,
        ),
    ]);
    let mut r = Request::new(item(1));
    r.other = Some(item(2));
    let page = graph.explore(r, &Viewer::default()).unwrap();
    let choices = page
        .groups
        .iter()
        .find(|g| g.title == "Between the two")
        .unwrap();
    assert_eq!(choices.items.len(), 1);
    assert_eq!(choices.items[0].title, "Two people");
    assert!(choices.items[0].reasons[0].contains("Person 2"));
}

#[test]
fn choose_an_unrelated_person_then_change_a_path_role_without_resetting_exclusions()
 {
    let graph = Catalog::build(vec![
        work(1, "Origin", &[], &[], 90),
        work(2, "Pair", &[(1, "Cast"), (2, "Director")], &[], 90),
        work(3, "Return", &[(1, "Director"), (2, "Cast")], &[], 90),
    ]);
    let get =
        |r: &Request| graph.explore(r.clone(), &Viewer::default()).unwrap();
    let mut choose = step(&Request::new(item(1)), View::Choose);
    choose.text = "person 1".into();
    let picker = get(&choose);
    let origin = picker.groups[0].items[0]
        .actions
        .iter()
        .find(|a| a.label == "Start with this person")
        .unwrap();
    assert_eq!(origin.request.source, Node::Person(1));
    let mut r = step(&origin.request, View::Trace);
    r.other = Some(Node::Person(2));
    r.omit.push(item(2));
    let trace = get(&r);
    let roles = get(&trace.actions[0].request);
    let director = &roles.groups[0]
        .actions
        .iter()
        .find(|a| a.label == "Director")
        .unwrap()
        .request;
    assert_eq!(director.omit, [item(2)]);
    assert_eq!(director.view, View::Trace);
    assert_eq!(get(director).groups[0].items[1].title, "Return");
    let cast = &roles.groups[0]
        .actions
        .iter()
        .find(|a| a.label == "Cast")
        .unwrap()
        .request;
    assert!(get(cast).groups.is_empty());
}

#[test]
fn a_shared_name_never_merges_people_and_picker_labels_keep_their_credits_apart()
 {
    let mut a = work(1, "Northern town", &[(41, "Cast")], &[], 90);
    let mut b = work(2, "Summer", &[(42, "Director")], &[], 100);
    a.credits[0].1 = "Álex James".into();
    b.credits[0].1 = "Álex James".into();
    let graph = Catalog::build(vec![a, b]);
    let mut choose = step(&Request::new(item(1)), View::Choose);
    choose.text = "alex james".into();
    let page = graph.explore(choose, &Viewer::default()).unwrap();
    let labels = &page.groups[0].items;
    assert_eq!(labels.len(), 2);
    assert_ne!(labels[0].subtitle, labels[1].subtitle);
    let mut path = step(&Request::new(item(1)), View::Trace);
    path.other = Some(item(2));
    assert!(
        graph
            .explore(path, &Viewer::default())
            .unwrap()
            .groups
            .is_empty()
    );
}

#[test]
fn two_details_can_support_a_theme_across_genres_without_creating_a_credit() {
    let mut a = work(1, "Switchboard", &[], &["switchboard operator"], 90);
    a.overview = "It all happens in one night.".into();
    let mut b = work(2, "Overtime", &[], &["night shift"], 90);
    b.genres = vec!["Comedy".into()];
    let noise = work(3, "Evening", &[], &["night"], 90);
    let graph = Catalog::build(vec![a, b, noise]);
    let mut q = Request::new(item(1));
    q.filters.outside_genres = true;
    let page = graph.explore(q.clone(), &Viewer::default()).unwrap();
    assert_eq!(page.groups[0].title, "Working through the night");
    assert_eq!(suggestions(&page, Kind::Similarity), ["Overtime"]);
    q.view = View::Trace;
    q.other = Some(item(2));
    assert!(
        graph
            .explore(q, &Viewer::default())
            .unwrap()
            .groups
            .is_empty()
    );
}
