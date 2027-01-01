//! Sources that somebody can try a console with, and what they offer.

use super::{
    cases, poster,
    titles::{Known, Stands, known, offered, titles},
};
use crate::{
    activity,
    origins::{
        About, Account, Comparison, Doubt, Here, Kind, Language, Likely,
        Numbers, Offer, Often, Origin, Overview, Part, Person, Plays, Preview,
        Refresh, Rule, Section, Side, Standing, Titles, Trouble, Unsure, Waits,
        Watched, Watching, Why,
    },
    review::{Candidate, Compared, Evidence, Fits},
};
use uuid::Uuid;

/// The libraries for films and for series.
const FILMS: Uuid = Uuid::from_u128(20);
const CHILDREN: Uuid = Uuid::from_u128(21);
const SERIES: Uuid = Uuid::from_u128(22);

/// Four sources: a provider, one whose catalogue somebody goes through for
/// the first time, one that has changed its password, and the server of a
/// friend who has not agreed yet.
pub fn origins() -> Vec<Origin> {
    let last = Refresh {
        began_at: "2026-12-25T15:02:00Z".into(),
        ended_at: Some("2026-12-25T15:04:10Z".into()),
        why: None,
        is_complete: true,
        listed: 13_460,
        added: 120,
        withdrawn: 14,
        held_back: 0,
        unreadable: 3,
        came_in: Some(14),
        expected: None,
    };
    let provider = Origin {
        id: Uuid::from_u128(300),
        kind: Kind::Xtream,
        name: "North TV".into(),
        address: "http://tv.example.org:8080/".into(),
        enabled: true,
        live: false,
        allowed_streams: Some(2),
        stream_limit: None,
        streams_in_use: 1,
        viewers: Some([1, 2, 3].map(Uuid::from_u128).into()),
        access_ends: Some("2027-03-14T00:00:00Z".into()),
        answered_at: Some("2026-12-25T18:46:00Z".into()),
        trouble: None,
        titles: Titles {
            films: 12_340,
            series: 1_120,
            films_taken: 612,
            episodes_taken: 3_411,
            series_taken: 87,
            films_unclear: 23,
            series_unclear: 0,
        },
        refresh: Some(last.clone()),
        code: None,
        rules: 3,
        next_look: Some("2026-12-26T03:00:00Z".into()),
        now: vec![Watching {
            user: Uuid::from_u128(2),
            name: "Ben".into(),
            title: "Arrival".into(),
            episode: None,
            height: Some(2_160),
        }],
    };
    let new = Origin {
        id: Uuid::from_u128(301),
        name: "Film shelf".into(),
        address: "https://films.example.org/".into(),
        streams_in_use: 0,
        viewers: None,
        access_ends: Some("2027-10-09T00:00:00Z".into()),
        titles: Titles {
            films: 4_120,
            ..Titles::default()
        },
        refresh: Some(Refresh {
            began_at: "2026-12-25T18:54:40Z".into(),
            ended_at: None,
            is_complete: false,
            listed: 4_120,
            added: 4_120,
            withdrawn: 0,
            unreadable: 0,
            came_in: None,
            expected: Some(6_645),
            ..last.clone()
        }),
        rules: 0,
        next_look: None,
        now: Vec::new(),
        ..provider.clone()
    };
    let refused = "It does not accept the user name and password. Enter them \
                   again.";
    let old = Origin {
        id: Uuid::from_u128(302),
        name: "Old account".into(),
        address: "http://old.example.org/".into(),
        streams_in_use: 0,
        viewers: None,
        access_ends: Some("2027-06-02T00:00:00Z".into()),
        answered_at: Some("2026-12-24T15:40:05Z".into()),
        titles: Titles {
            films: 3_020,
            films_taken: 41,
            ..Titles::default()
        },
        trouble: Some(Trouble {
            code: "source-sign-in".into(),
            why: refused.into(),
            since: "2026-12-24T15:40:05Z".into(),
        }),
        refresh: Some(Refresh {
            why: Some(refused.into()),
            is_complete: false,
            listed: 0,
            added: 0,
            withdrawn: 0,
            unreadable: 0,
            came_in: None,
            ..last
        }),
        rules: 1,
        now: Vec::new(),
        ..provider.clone()
    };
    let friend = Origin {
        id: Uuid::from_u128(303),
        kind: Kind::Peer,
        name: "Cinema Berg".into(),
        address: "ferrex://connect/v1/eyJzZXJ2ZXIiOiJiZXJnIn0".into(),
        allowed_streams: None,
        streams_in_use: 0,
        viewers: None,
        access_ends: None,
        answered_at: None,
        titles: Titles::default(),
        trouble: Some(Trouble {
            code: "source-waiting".into(),
            why: "Its owner has not agreed yet. Compare the digits with them."
                .into(),
            since: "2026-12-25T18:50:00Z".into(),
        }),
        refresh: None,
        code: Some("314 159".into()),
        rules: 0,
        next_look: None,
        now: Vec::new(),
        ..provider.clone()
    };
    vec![provider, new, old, friend]
}

/// Whether nobody has said yet what should come in from this one.
fn is_new(source: Uuid) -> bool {
    source == Uuid::from_u128(301)
}

/// What a login may do that somebody tries.
pub fn account() -> Account {
    Account {
        allowed_streams: Some(2),
        access_ends: Some("2027-10-09T00:00:00Z".into()),
        films: Some(6_210),
        series: Some(435),
    }
}

/// Series of two sections that come in while somebody looks.
const SOON: [(&str, i64); 2] = [("Crime", 40), ("Kids", 14)];

/// The parts of a catalogue.
pub fn sections(source: Uuid) -> Vec<Section> {
    // Their names, with how much is in them, in a library and unclear.
    let films: &[(&str, i64, i64, i64)] = match is_new(source) {
        true => &[
            ("Neu auf Deutsch", 312, 0, 0),
            ("Films in 4K", 906, 0, 0),
            ("Kinder", 420, 0, 0),
            ("Klassiker", 388, 0, 0),
            ("Action", 731, 0, 0),
            ("Dokumentationen", 518, 0, 0),
            ("Drama", 845, 0, 0),
        ],
        false => &[
            ("New releases", 214, 196, 11),
            ("4K films", 1_840, 312, 12),
            ("Kids", 640, 96, 0),
            ("Drama", 3_120, 8, 0),
            ("Comedy", 1_904, 0, 0),
            ("Action", 1_377, 0, 0),
            ("Crime", 1_212, 0, 0),
            ("Documentaries", 804, 0, 0),
            ("Concerts", 618, 0, 0),
            ("Classics", 611, 0, 0),
        ],
    };
    let series: &[(&str, i64, i64, i64)] = match is_new(source) {
        true => &[],
        false => &[
            ("New releases", 96, 0, 0),
            ("Crime", 310, 52, 0),
            ("Kids", 204, 35, 0),
            ("Drama", 340, 0, 0),
            ("Documentaries", 170, 0, 0),
        ],
    };
    let of = |series: bool, all: &[(&str, i64, i64, i64)]| {
        let all = all.iter().zip(1..);
        let all = all.map(|((name, titles, taken, unclear), key)| Section {
            key: key.to_string(),
            series,
            name: (*name).into(),
            titles: *titles,
            taken: Some(*taken),
            unclear: *unclear,
            soon: SOON
                .iter()
                .find(|(soon, _)| series && soon == name)
                .map_or(0, |(_, some)| *some),
        });
        all.collect::<Vec<_>>()
    };
    [of(false, films), of(true, series)].concat()
}

/// The languages in it.
pub fn languages(source: Uuid) -> Vec<Language> {
    let films: &[(&str, i64)] = match is_new(source) {
        true => &[("en", 1_960), ("de", 1_804), ("fr", 101)],
        false => &[
            ("en", 6_034),
            ("de", 4_210),
            ("fr", 812),
            ("ja", 344),
            ("tr", 290),
            ("it", 265),
            ("zh", 61),
        ],
    };
    let series: &[(&str, i64)] = match is_new(source) {
        true => &[],
        false => &[("en", 702), ("de", 388), ("fr", 30)],
    };
    let of = |series: bool, all: &[(&str, i64)]| {
        let all = all.iter().map(|(code, titles)| Language {
            code: (*code).into(),
            series,
            titles: *titles,
        });
        all.collect::<Vec<_>>()
    };
    [of(false, films), of(true, series)].concat()
}

/// Titles that nobody can be sure about: why, how many have the same name,
/// how long it is and how long it should be, and the year of the one that
/// has its length.
type Doubtful = (&'static str, Unsure, usize, u32, u32, u16);
const DOUBTFUL: [Doubtful; 23] = {
    use Unsure::{CutShort, Length, Nothing, Several};
    [
        ("The Fall", Several, 2, 117, 0, 2006),
        ("Solaris", Several, 2, 167, 0, 1972),
        ("Suspiria", Several, 2, 99, 0, 1977),
        ("Metropolis", Length, 1, 82, 153, 0),
        ("Kiki's Delivery Service", Nothing, 0, 103, 0, 1989),
        ("Wings of Desire", CutShort, 0, 128, 0, 1987),
        ("Ran", Several, 3, 162, 0, 1985),
        ("Her", Several, 4, 0, 0, 0),
        ("The Thing", Several, 2, 109, 0, 1982),
        ("Psycho", Several, 2, 109, 0, 1960),
        ("Back to the Future", CutShort, 0, 116, 0, 1985),
        ("Heat", Several, 3, 170, 0, 1995),
        ("Drive", Several, 3, 100, 0, 2011),
        ("Up", Several, 2, 96, 0, 2009),
        ("North by Northwest", CutShort, 0, 136, 0, 1959),
        ("Gravity", Several, 2, 91, 0, 2013),
        ("Zodiac", Several, 2, 157, 0, 2007),
        ("Groundhog Day", CutShort, 0, 101, 0, 1993),
        ("Vertigo", Several, 2, 128, 0, 1958),
        ("Alien", Several, 2, 117, 0, 1979),
        ("Lawrence of Arabia", CutShort, 0, 227, 0, 1962),
        ("Fargo", Several, 2, 98, 0, 1996),
        ("It's a Wonderful Life", CutShort, 0, 130, 0, 1946),
    ]
};
/// The one with the years 2006 and 2019 that Review has among its files too.
const THE_FALL: u64 = 14_784;
/// Those without a picture of their own.
const BARE: [&str; 4] = [
    "A Separation",
    "Fallen Leaves",
    "The Seventh Seal",
    "The 400 Blows",
];

/// Its number at TMDB. Only the one that Review knows is the real one.
fn tmdb(one: &Known) -> u64 {
    match one.name {
        "The Fall" => THE_FALL,
        _ => 10_000 + one.number as u64,
    }
}

fn doubt(name: &str) -> Option<Doubt> {
    let mut all = DOUBTFUL.iter();
    let (_, why, namesakes, minutes, expected, year) =
        all.find(|(known, ..)| *known == name)?;
    let some = |minutes: u32| Some(minutes).filter(|long| *long > 0);
    let one = known(name);
    let likely = (*year > 0).then(|| Likely {
        tmdb: tmdb(one),
        title: one.name.into(),
        year: Some(*year),
    });
    Some(Doubt {
        why: *why,
        namesakes: *namesakes,
        minutes: some(*minutes),
        expected: some(*expected),
        likely,
    })
}

/// A title as the provider offers it.
fn offer(one: &Known, language: &str, stands: Stands) -> Offer {
    let is_unclear = stands == Stands::Unclear;
    let hdr = one.year > 2_012;
    let size = if hdr { "4K HDR" } else { "4K" };
    let is_taken = matches!(stands, Stands::In | Stands::Beside);
    let in_it = |beside_own| Standing::In {
        library: FILMS,
        beside_own,
    };
    Offer {
        id: Uuid::from_u128(400 + one.number),
        name: format!("{} | {} {size}", language.to_uppercase(), one.name),
        title: one.name.into(),
        year: (!is_unclear).then_some(one.year as i16),
        language: Some(language.into()),
        height: Some(2_160),
        hdr,
        adult: false,
        sections: match one.name {
            "Annihilation" => vec!["1".into(), "2".into()],
            _ => vec!["2".into()],
        },
        tmdb_id: is_taken.then(|| tmdb(one) as i64),
        is_doubtful: is_unclear,
        take: (stands == Stands::LeftOut).then_some(false),
        is_taken,
        origin: Some(Uuid::from_u128(300)),
        series: false,
        cover: (!BARE.contains(&one.name)).then(|| poster(one.number)),
        standing: Some(match stands {
            Stands::In => in_it(false),
            Stands::Beside => in_it(true),
            Stands::Out => Standing::Out { why: Why::Language },
            Stands::Unclear => Standing::Unclear,
            Stands::LeftOut => Standing::LeftOut,
        }),
        // The rules take what is in German or in English.
        rule: ["de", "en"].contains(&language).then_some(0),
        doubt: doubt(one.name).filter(|_| is_unclear),
    }
}

/// A page of the catalogue.
pub fn offers(source: Uuid) -> Vec<Offer> {
    let all = offered().filter_map(|one| {
        let (language, stands) = one.offered?;
        let offer = offer(one, language, stands);
        if !is_new(source) {
            return Some(offer);
        }
        Some(Offer {
            tmdb_id: None,
            is_doubtful: false,
            take: None,
            is_taken: false,
            origin: Some(source),
            standing: Some(Standing::Out { why: Why::NoRule }),
            rule: None,
            doubt: None,
            ..offer
        })
    });
    all.collect()
}

/// Every title that waits for somebody to say which one it is.
pub fn unclear() -> Vec<Offer> {
    let all = DOUBTFUL.iter().map(|(name, ..)| {
        let one = known(name);
        let language = one.offered.map_or("en", |(language, _)| language);
        offer(one, language, Stands::Unclear)
    });
    all.collect()
}

/// A file of this server.
fn own() -> Plays {
    Plays {
        from: None,
        height: Some(1_080),
        hdr: false,
        languages: vec!["de".into(), "en".into()],
        episodes: None,
    }
}

/// Everything about one title.
pub fn about(offer: &Offer) -> About {
    let about = About {
        offer: offer.clone(),
        minutes: offer.doubt.as_ref().and_then(|doubt| doubt.minutes),
        by: None,
        story: None,
        backdrop: None,
        here: None,
    };
    let from_it = Plays {
        from: Some("North TV".into()),
        height: offer.height,
        hdr: offer.hdr,
        languages: offer.language.iter().cloned().collect(),
        episodes: None,
    };
    let here = |plays| {
        Some(Here {
            library: FILMS,
            plays,
        })
    };
    match offer.standing {
        _ if offer.title == "Annihilation" => About {
            minutes: Some(115),
            by: Some("Alex Garland".into()),
            story: Some(
                "Five women walk into a place that changes whatever goes in."
                    .into(),
            ),
            backdrop: Some(wide(800)),
            here: here(vec![own(), from_it]),
            ..about
        },
        Some(Standing::In {
            beside_own: true, ..
        }) => About {
            here: here(vec![own(), from_it]),
            ..about
        },
        Some(Standing::In { .. }) => About {
            here: here(vec![from_it]),
            ..about
        },
        _ => about,
    }
}

/// Where a wide picture is.
pub(super) fn wide(number: u128) -> String {
    activity::picture(Uuid::from_u128(number))
}

/// What helps to say which title one is.
pub fn compared(offer: &Offer) -> Comparison {
    let doubt = offer.doubt.clone().unwrap_or_default();
    let evidence = |year: Option<i32>, length: Fits| {
        let year = match offer.year.map(i32::from).zip(year) {
            Some((said, year)) if said == year => Fits::Same,
            Some(_) => Fits::Different,
            None => Fits::Unknown,
        };
        let all = [
            (Evidence::Title, Fits::Same),
            (Evidence::Year, year),
            (Evidence::Length, length),
        ];
        let compared = |(evidence, fits)| Compared { evidence, fits };
        all.map(compared).into()
    };
    let minutes = match offer.is_unclear() {
        true => doubt.minutes,
        false => Some(115),
    };
    let comparison = Comparison {
        offer: offer.clone(),
        from: "North TV".into(),
        sections: vec!["4K films".into()],
        minutes,
        by: None,
        story: None,
        claim: None,
        candidates: Vec::new(),
    };
    if offer.title == "The Fall" {
        let mut candidates = cases().remove(0).candidates;
        let stories = [
            "In a hospital, an injured stuntman tells a little girl a story",
            "A masked crowd shakes a man out of a tree",
        ];
        let lengths = [Fits::Same, Fits::Different];
        let all = candidates.iter_mut().zip(stories.into_iter().zip(lengths));
        for (one, (story, length)) in all {
            one.story = Some(story.into());
            one.fits = evidence(one.year, length);
            one.backdrop = one.poster.is_some().then(|| wide(801));
        }
        candidates[0].poster.clone_from(&offer.cover);
        candidates[0].here = Some(Here {
            library: FILMS,
            plays: vec![own()],
        });
        return Comparison {
            story: Some(
                "An injured stuntman tells a girl a fantastic story".into(),
            ),
            candidates,
            ..comparison
        };
    }
    let one = known(&offer.title);
    let candidate = |year: i32, minutes, fits| Candidate {
        tmdb: tmdb(one) + (one.year - year).unsigned_abs() as u64,
        title: one.name.into(),
        year: Some(year),
        note: None,
        by: None,
        minutes,
        spoken: Vec::new(),
        poster: (year == one.year).then(|| poster(one.number)),
        backdrop: None,
        story: None,
        here: None,
        fits: evidence(Some(year), fits),
    };
    let is_right = doubt.likely.is_some() || !offer.is_unclear();
    let length = match (is_right, doubt.expected) {
        (true, _) => Fits::Same,
        (_, Some(_)) => Fits::Different,
        _ => Fits::Unknown,
    };
    let long = doubt.expected.or(minutes);
    let mut candidates = vec![candidate(one.year, long, length)];
    // One that is clear can still be another one of the same name.
    let (others, apart) = match offer.is_unclear() {
        true => (1..doubt.namesakes as i32, 17),
        false => (1..2, -17),
    };
    let other = minutes.map_or(Fits::Unknown, |_| Fits::Different);
    candidates.extend(others.map(|at| {
        candidate(one.year + apart * at, Some(88 + at as u32), other)
    }));
    candidates[0].here = about(offer).here;
    Comparison {
        candidates,
        ..comparison
    }
}

/// Titles that it could be, for somebody who searches.
pub fn titles_like() -> Vec<Candidate> {
    cases().remove(0).candidates
}

/// How many titles there are. `section` is the key of the only one that
/// somebody looks at.
pub fn numbers(source: Uuid, series: bool, section: Option<&str>) -> Numbers {
    if let Some(key) = section {
        let mut all = sections(source).into_iter();
        let one = all.find(|one| one.series == series && one.key == key);
        return one.map_or_else(Numbers::default, |one| Numbers {
            all: one.titles,
            taken: one.taken.unwrap_or_default(),
            unclear: one.unclear,
            decided: one.taken.unwrap_or_default().min(9),
            soon: one.soon,
        });
    }
    let all = origins().into_iter().find(|one| one.id == source);
    let (all, taken, unclear) =
        all.map(|one| one.titles.of(series)).unwrap_or_default();
    Numbers {
        all,
        taken,
        unclear,
        decided: if unclear > 0 { 22 } else { 0 },
        soon: match series && taken > 0 {
            true => SOON.iter().map(|(_, some)| some).sum(),
            false => 0,
        },
    }
}

/// What came last.
const NEWEST: [&str; 26] = [
    "Flow",
    "Conclave",
    "The Wild Robot",
    "Sentimental Value",
    "The Phoenician Scheme",
    "Nosferatu",
    "Mickey 17",
    "No Other Choice",
    "The Brutalist",
    "A Real Pain",
    "The Seed of the Sacred Fig",
    "Perfect Days",
    "Anatomy of a Fall",
    "Sinners",
    "Bugonia",
    "Hamnet",
    "Blade Runner 2049",
    "Paddington 2",
    "Parasite",
    "Wolfwalkers",
    "Isle of Dogs",
    "Children of Men",
    "Moonrise Kingdom",
    "Howl's Moving Castle",
    "Song of the Sea",
    "Akira",
];
/// What people watched in the last days, and how often.
const WATCHED: [(&str, i64); 14] = [
    ("The Grand Budapest Hotel", 6),
    ("Spirited Away", 5),
    ("The Wild Robot", 4),
    ("Paddington 2", 4),
    ("Dark", 4),
    ("Conclave", 3),
    ("Flow", 3),
    ("Shaun the Sheep", 3),
    ("Arrival", 2),
    ("Perfect Days", 2),
    ("Chicken Run", 2),
    ("Hilda", 1),
    ("Ponyo", 1),
    ("Howl's Moving Castle", 1),
];
/// What nobody can play while one source refuses its password.
const WAITING: [&str; 10] = [
    "The Great Beauty",
    "The Seventh Seal",
    "Suspiria",
    "Stalker",
    "Playtime",
    "Solaris",
    "In the Mood for Love",
    "Cl\u{e9}o from 5 to 7",
    "The 400 Blows",
    "La Haine",
];
/// What else the rules bring once somebody has added one more section.
const MORE: [&str; 55] = [
    "Moonlight",
    "Casablanca",
    "Lady Bird",
    "Das Boot",
    "The Piano",
    "Magnolia",
    "Nomadland",
    "12 Angry Men",
    "Paterson",
    "Undine",
    "The Favourite",
    "Phoenix",
    "Boyhood",
    "The Tin Drum",
    "Columbus",
    "There Will Be Blood",
    "Carol",
    "System Crasher",
    "The Apartment",
    "Days of Heaven",
    "T\u{e1}r",
    "Minari",
    "Transit",
    "Brooklyn",
    "Barry Lyndon",
    "Victoria",
    "The Father",
    "Great Freedom",
    "Little Women",
    "Citizen Kane",
    "A Ghost Story",
    "Phantom Thread",
    "In the Aisles",
    "Gattaca",
    "Women Talking",
    "Before Sunrise",
    "The Zone of Interest",
    "The Straight Story",
    "Passing",
    "Room",
    "The White Ribbon",
    "The Florida Project",
    "Nowhere in Africa",
    "The Hours",
    "Manchester by the Sea",
    "Sunset Boulevard",
    "Gundermann",
    "The Tree of Life",
    "The Master",
    "The Banshees of Inisherin",
    "The Elephant Man",
    "Never Look Away",
    "First Cow",
    "Good Night, and Good Luck",
    "The Assistant",
];

/// How often each of them was watched.
pub(super) fn often(all: &[(&str, i64)]) -> Vec<Often> {
    let all = all.iter().map(|(name, times)| Often {
        title: known(name).title(),
        times: *times,
    });
    all.collect()
}

/// What a source brings, and what people watch from it.
pub fn overview(source: Uuid) -> Overview {
    let person = |id: u128, name: &str, may, last_at: Option<&str>| Person {
        id: Uuid::from_u128(id),
        name: name.into(),
        may,
        last_at: last_at.map(Into::into),
        now: false,
    };
    let is_old = source == Uuid::from_u128(302);
    if is_old || is_new(source) {
        let names = [(1, "Anna"), (2, "Ben"), (3, "Clara"), (4, "Guest")];
        let people = names.map(|(id, name)| person(id, name, true, None));
        return Overview {
            watched: Watched {
                days: vec![0; 30],
                ..Watched::default()
            },
            people: people.into(),
            waits: is_old.then(|| Waits {
                films: 29,
                series: 0,
                titles: titles(&WAITING),
            }),
            ..Overview::default()
        };
    }
    let days = [
        1, 0, 2, 1, 0, 3, 2, 0, 1, 1, 0, 2, 4, 1, 0, 0, 2, 1, 3, 1, 0, 1, 2, 0,
        1, 3, 2, 1, 4, 2,
    ];
    Overview {
        newest: titles(&NEWEST),
        came_today: 14,
        watched: Watched {
            days: days.into(),
            people: 3,
            titles: often(&WATCHED),
        },
        people: vec![
            person(1, "Anna", true, Some("2026-12-24T20:10:00Z")),
            Person {
                now: true,
                ..person(2, "Ben", true, Some("2026-12-25T18:57:00Z"))
            },
            person(3, "Clara", true, Some("2026-12-18T17:30:00Z")),
            person(4, "Guest", false, None),
        ],
        unclear: unclear().into_iter().take(8).collect(),
        waits: None,
        films: Some(numbers(source, false, None)),
        series: Some(numbers(source, true, None)),
    }
}

/// What is taken from it by itself: films of some sections, those for
/// children, and two sections of series.
pub fn rules(source: Uuid) -> Vec<Rule> {
    let of = |keys: &[&str]| {
        Some(
            keys.iter()
                .map(|key| (*key).into())
                .collect::<Vec<String>>(),
        )
    };
    let films = Rule {
        series: false,
        library: FILMS,
        sections: of(&["1", "2"]),
        languages: of(&["de", "en"]),
        min_height: Some(720),
        adult: false,
        unsure: false,
    };
    let children = Rule {
        library: CHILDREN,
        sections: of(&["3"]),
        languages: of(&["de"]),
        min_height: None,
        ..films.clone()
    };
    let series = Rule {
        series: true,
        library: SERIES,
        sections: of(&["2", "3"]),
        ..films.clone()
    };
    match is_new(source) {
        true => Vec::new(),
        false => vec![films, children, series],
    }
}

/// What rules do, those that count or others.
pub fn preview(source: Uuid, rules: &[Rule]) -> Preview {
    if is_new(source) {
        let (comes, why) = match rules {
            [] => (0, Why::NoRule),
            _ => (802, Why::Section),
        };
        let films = Side {
            comes,
            out: vec![(why, 4_120 - comes)],
            ..Side::default()
        };
        return Preview {
            taken: comes,
            films: Some(films),
            series: Some(Side::default()),
            rules: rules.iter().map(|_| comes).collect(),
            ..Preview::default()
        };
    }
    let films = Side {
        comes: 0,
        leaves: 0,
        stays: 612,
        unclear: 23,
        picked: 8,
        left_out: 14,
        out: vec![
            (Why::Section, 9_638),
            (Why::Language, 1_731),
            (Why::NoLanguage, 318),
            (Why::Small, 4),
        ],
    };
    let series = Side {
        stays: 87,
        out: vec![(Why::Section, 1_033)],
        ..Side::default()
    };
    let mut brings = vec![508, 96, 87];
    let is_other = rules != self::rules(source);
    let films = match is_other {
        true => Side {
            comes: 214,
            leaves: 31,
            stays: 581,
            unclear: 11,
            out: vec![(Why::Section, 9_424), (Why::Language, 2_096)],
            ..films
        },
        false => films,
    };
    if is_other {
        brings = vec![691, 96, 87];
        brings.resize(rules.len(), 0);
    }
    Preview {
        taken: films.comes + films.stays + films.unclear + series.stays,
        here: 311,
        doubtful: films.unclear,
        untold: 318,
        films: Some(films),
        series: Some(series),
        rules: brings,
    }
}

/// The titles that they do it to.
pub fn foreseen(source: Uuid, part: Part) -> Vec<Offer> {
    let of = |names: &[&str]| {
        let all = names.iter().map(|name| {
            let one = known(name);
            let language = one.offered.map_or("de", |(language, _)| language);
            offer(one, language, Stands::In)
        });
        all.collect::<Vec<_>>()
    };
    match part {
        Part::Comes if is_new(source) => {
            of(&[&NEWEST[..], &MORE[..30]].concat())
        }
        Part::Comes => of(&MORE),
        Part::Leaves => of(&MORE[40..]),
        Part::Stays => of(&NEWEST),
        Part::Unclear => unclear().into_iter().take(11).collect(),
    }
}
