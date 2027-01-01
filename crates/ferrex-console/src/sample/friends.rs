//! What friends may use here, for somebody who tries a console.

use super::{
    catalogue::{often, wide},
    titles::{known, titles},
};
use crate::{
    origins::Watched,
    shares::{
        Asking, Choice, Collection, Content, Invited, Limits, Plan, Play,
        Playing, Seen, Share, Stage, Title, Use, Viewer,
    },
};
use uuid::Uuid;

const TB: f64 = 1_099_511_627_776.0;
/// The libraries that can be shared.
const FILMS: Uuid = Uuid::from_u128(20);
const CHILDREN: Uuid = Uuid::from_u128(21);
const SERIES: Uuid = Uuid::from_u128(22);
const HOME: Uuid = Uuid::from_u128(23);

/// Four friends: one watches, one asks to get in, one has an invitation and
/// one has enough.
pub fn shares() -> Vec<Share> {
    let share = Share {
        id: Uuid::from_u128(500),
        name: "Mira and family".into(),
        own_name: "Attic".into(),
        stage: Stage::Active,
        caller_name: Some("Cinema Hill".into()),
        code: None,
        invitation_ends: None,
        asked_at: Some("2026-11-28T17:00:00Z".into()),
        agreed_at: Some("2026-11-28T17:20:00Z".into()),
        ended_at: None,
        ended_by_them: false,
        limits: Limits {
            streams: 2,
            viewers: Some(5),
            max_height: Some(1_080),
            ends_at: Some("2027-01-31T23:00:00Z".into()),
        },
        streams_in_use: 1,
    };
    let asks = Share {
        id: Uuid::from_u128(501),
        name: "Theo".into(),
        stage: Stage::Asked,
        caller_name: Some("Theo\u{2019}s flat".into()),
        code: Some("271 828".into()),
        asked_at: Some("2026-12-25T18:40:00Z".into()),
        agreed_at: None,
        limits: Limits {
            max_height: None,
            ends_at: None,
            ..share.limits.clone()
        },
        streams_in_use: 0,
        ..share.clone()
    };
    let invited = Share {
        id: Uuid::from_u128(502),
        name: "Dana".into(),
        stage: Stage::Invited,
        caller_name: None,
        code: None,
        invitation_ends: Some("2026-12-31T18:40:00Z".into()),
        asked_at: None,
        limits: Limits {
            max_height: Some(1_080),
            ..asks.limits.clone()
        },
        ..asks.clone()
    };
    let ended = Share {
        id: Uuid::from_u128(503),
        name: "Old neighbours".into(),
        stage: Stage::Ended,
        caller_name: Some("Number 12".into()),
        code: None,
        agreed_at: Some("2026-06-02T17:20:00Z".into()),
        ended_at: Some("2026-12-23T18:00:00Z".into()),
        ended_by_them: true,
        ..asks.clone()
    };
    vec![share, asks, invited, ended]
}

/// The libraries that can be shared.
pub fn choices() -> Vec<Choice> {
    let choice = |library, name: &str, titles, others, tb: f64| Choice {
        library,
        name: name.into(),
        series: library == SERIES,
        titles,
        others,
        bytes: (tb * TB) as i64,
    };
    vec![
        choice(FILMS, "Films", 1_204, 549, 5.1),
        choice(SERIES, "Series", 87, 87, 4.6),
        choice(CHILDREN, "Children", 318, 0, 3.4),
        choice(HOME, "Home videos", 412, 0, 120.0 / 1_024.0),
    ]
}

/// The collections that can be.
pub fn collections() -> Vec<Collection> {
    let all: [(&str, &[(Uuid, i64)]); 4] = [
        ("Christmas films", &[(FILMS, 18), (CHILDREN, 6)]),
        ("Everything by Miyazaki", &[(FILMS, 11)]),
        ("Film noir", &[(FILMS, 31)]),
        ("Watch with the kids", &[(FILMS, 8), (CHILDREN, 40)]),
    ];
    let all = all.into_iter().zip(520..);
    let all = all.map(|((title, libraries), id)| Collection {
        id: Uuid::from_u128(id),
        title: title.into(),
        titles: libraries.iter().map(|(_, titles)| titles).sum(),
        libraries: libraries.into(),
    });
    all.collect()
}

/// Titles that somebody finds to share, or to leave out.
pub fn shared_titles() -> Vec<Title> {
    let all = [
        ("Ratatouille", CHILDREN),
        ("Coraline", CHILDREN),
        ("The Shining", FILMS),
    ];
    let all = all.map(|(name, library)| {
        let one = known(name);
        Title {
            id: Uuid::from_u128(one.number),
            series: false,
            title: one.name.into(),
            year: Some(one.year),
            library,
            poster: one.title().poster,
        }
    });
    all.into()
}

/// Files of this server, the best known first.
const KNOWN: [&str; 51] = [
    "Alien",
    "The Muppet Christmas Carol",
    "Arrival",
    "Some Like It Hot",
    "2001: A Space Odyssey",
    "Ratatouille",
    "The Third Man",
    "Spirited Away",
    "Jaws",
    "It's a Wonderful Life",
    "Mad Max: Fury Road",
    "Coraline",
    "Vertigo",
    "Fantastic Mr. Fox",
    "Interstellar",
    "Groundhog Day",
    "Blade Runner",
    "Klaus",
    "Hot Fuzz",
    "Lawrence of Arabia",
    "Annihilation",
    "Local Hero",
    "Heat",
    "WALL\u{b7}E",
    "Psycho",
    "The Fall",
    "Back to the Future",
    "Rear Window",
    "Knives Out",
    "Up",
    "Goodfellas",
    "The Nightmare Before Christmas",
    "Trainspotting",
    "North by Northwest",
    "The Matrix",
    "The Big Lebowski",
    "Dune",
    "Gremlins",
    "Taxi Driver",
    "Inception",
    "Life of Brian",
    "Gravity",
    "Shaun of the Dead",
    "The Thing",
    "Withnail and I",
    "Memento",
    "Fargo",
    "Die Hard",
    "Zodiac",
    "Drive",
    "Singin' in the Rain",
];

/// What the other side sees of such a share.
pub fn sees(plan: &Plan, series: bool) -> Seen {
    let content = &plan.content;
    let choices = choices();
    let shared = |library: &Uuid| content.libraries.contains(library);
    let whole = |series: bool| {
        let all = choices.iter().filter(|one| one.series == series);
        let all = all.filter(|one| shared(&one.library));
        all.map(|one| one.titles).sum::<i64>()
    };
    let collections = collections().into_iter();
    let collections =
        collections.filter(|one| content.collections.contains(&one.id));
    let parts = collections.flat_map(|one| one.libraries);
    let parts = parts.filter(|(library, _)| !shared(library));
    let parts: i64 = parts.map(|(_, titles)| titles).sum();
    let single = content.films.iter();
    let single = single.map(|(_, is_in)| if *is_in { 1 } else { -1 });
    let films = whole(false) + parts + single.sum::<i64>();
    let titles = match series {
        true => titles(&["Dark", "Shaun the Sheep", "Hilda"]),
        false => titles(&KNOWN),
    };
    let (films, series) = (films, whole(true));
    Seen {
        films,
        series,
        titles: if films + series > 0 {
            titles
        } else {
            Vec::new()
        },
    }
}

/// What is in the first one.
fn content() -> Content {
    Content {
        libraries: vec![FILMS, SERIES],
        ..Content::default()
    }
}

/// What the other side sees of the first one: its films, or its series.
pub fn seen(series: bool) -> Seen {
    let plan = Plan {
        content: content(),
        max_height: None,
    };
    sees(&plan, series)
}

/// What they watched in the last days, and how often.
const WATCHED: [(&str, i64); 17] = [
    ("Fantastic Mr. Fox", 7),
    ("Groundhog Day", 5),
    ("Alien", 4),
    ("Some Like It Hot", 3),
    ("Arrival", 3),
    ("Hot Fuzz", 2),
    ("Spirited Away", 2),
    ("Local Hero", 2),
    ("The Third Man", 2),
    ("Heat", 1),
    ("WALL\u{b7}E", 1),
    ("Klaus", 1),
    ("Vertigo", 1),
    ("Up", 1),
    ("Fargo", 1),
    ("Jaws", 1),
    ("Rear Window", 1),
];

/// What is in the first one, and what was watched.
pub fn used() -> Use {
    let play = |alias: &str, title: &str, began: &str, bytes| Play {
        alias: alias.into(),
        title: title.into(),
        began_at: format!("2026-12-{began}:00Z"),
        last_at: format!("2026-12-{began}:59Z"),
        bytes,
    };
    let viewer = |alias: &str, last: &str, plays| Viewer {
        alias: alias.into(),
        last_at: format!("2026-12-{last}:00Z"),
        plays,
        now: false,
    };
    let days = [
        0, 1, 2, 1, 0, 1, 2, 3, 1, 0, 0, 1, 2, 2, 1, 0, 0, 1, 3, 2, 1, 1, 0, 1,
        2, 3, 1, 2, 1, 3,
    ];
    let fox = "Fantastic Mr. Fox";
    Use {
        content: content(),
        titles: Vec::new(),
        plays: vec![
            play("Quiet Owl", "Fantastic Mr. Fox (2009)", "25T18:20", 2 << 30),
            play("Brave Fox", "Heat (1995)", "23T19:30", 7 << 30),
            play("Calm Heron", "Up (2009)", "14T17:05", 4 << 30),
        ],
        films: Some(1_204),
        series: Some(87),
        watched: Some(Watched {
            days: days.into(),
            people: 3,
            titles: often(&WATCHED),
        }),
        viewers: vec![
            Viewer {
                now: true,
                ..viewer("Quiet Owl", "25T18:57", 21)
            },
            viewer("Brave Fox", "23T21:10", 12),
            viewer("Calm Heron", "14T18:40", 5),
        ],
        now: vec![Playing {
            alias: "Quiet Owl".into(),
            title: known(fox).title(),
            episode: None,
            height: Some(1_080),
            bit_rate: Some(12_000_000),
            backdrop: Some(wide(802)),
        }],
    }
}

/// What is in any of them.
pub fn used_by(share: &Share) -> Use {
    let first = used();
    let nobody = Use {
        plays: Vec::new(),
        viewers: Vec::new(),
        now: Vec::new(),
        watched: Some(Watched {
            days: vec![0; 30],
            ..Watched::default()
        }),
        ..first.clone()
    };
    match share.stage {
        Stage::Active => first,
        Stage::Invited => Use {
            content: Content {
                collections: vec![collections()[0].id],
                films: shared_titles()
                    .iter()
                    .map(|one| (one.id, one.library != FILMS))
                    .collect(),
                ..first.content
            },
            titles: shared_titles(),
            films: Some(1_211),
            ..nobody
        },
        _ => Use {
            content: Content {
                libraries: vec![FILMS],
                ..Content::default()
            },
            series: Some(0),
            ..nobody
        },
    }
}

/// A new share with the only copy of its invitation.
pub fn invited() -> Invited {
    let share = Share {
        invitation_ends: Some("2027-01-01T18:58:00Z".into()),
        ..shares().remove(2)
    };
    let link = "ferrex://share/v1/eyJzZXJ2ZXIiOnsic2VydmVyX2lkIjoiNmYxYjZkNmMt\
                MzU0Yi00YzhkLTlkNzEtNWM0Yjc4ZTBhMWQyIn0sIm5hbWUiOiJBdHRpYyIsIn\
                NlY3JldCI6InE3bTJ4azV2dGQ0aG4zd3phNmJjcGYyanJlNXlzZzd1In0";
    Invited {
        share,
        link: link.into(),
    }
}

/// What comes of an invitation that somebody uses.
pub fn asking() -> Asking {
    Asking {
        origin: Uuid::from_u128(303),
        code: "314 159".into(),
    }
}
