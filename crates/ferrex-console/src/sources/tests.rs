//! What the pages about sources say, with the household of the samples.

use super::{catalogue, rules::Edit, *};
use crate::{
    Mood,
    desk::{Desk, Effect, Message, tests::desk},
    origins::{self, Why},
    sample,
};

/// A desk at a part of one of the sources.
fn at(source: usize, tab: Tab) -> Desk {
    let mut desk = desk();
    for news in sample::news() {
        desk.update(news);
    }
    let id = sample::origins()[source].id;
    goes_on(&mut desk, Message::OpenSource(id, tab));
    desk
}

fn goes_on(desk: &mut Desk, message: Message) {
    let effects = desk.update(message);
    sample::settle(desk, effects);
}

fn edits(desk: &mut Desk, all: impl IntoIterator<Item = Edit>) {
    for edit in all {
        goes_on(desk, Message::Taking(rules::Action::Edit(0, edit)));
    }
}

fn clock() -> Clock {
    Clock::new(sample::NOW, 60)
}

#[test]
fn the_list_says_how_every_source_is() {
    let all = sample::origins();
    let said = all.iter().map(|one| {
        let row = one.row(&clock());
        let aside = row.aside.map(|(some, _)| some).unwrap_or_default();
        (row.words, row.mood, aside, one.note(&clock()).0)
    });
    let is = |(words, mood, aside, note): (&str, _, &str, &str)| {
        (words.to_owned(), mood, aside.to_owned(), note.to_owned())
    };
    let note = "Provider, looked through 3 hours ago, \
                next\u{a0}at\u{a0}04:00";
    let north = ("23 to decide", Mood::Wrong, "699", note);
    let note = "Provider, connected just now";
    let new = ("Looking through it", Mood::Busy, "0", note);
    let note = "Provider, no access since yesterday 16:40";
    let old = ("Refuses its password", Mood::Wrong, "41", note);
    let note = "Its owner still has to let you in";
    let friend = ("Compare the digits", Mood::Wrong, "", note);
    let all = said.collect::<Vec<_>>();
    assert_eq!(all, [north, new, old, friend].map(is));
    let look = sample::origins()[1].refresh.clone().unwrap();
    let so_far = "4,120 titles so far, about 2 minutes left";
    assert_eq!(look.so_far(&clock()), so_far);
    assert!((look.done().unwrap() - 0.62).abs() < 0.01);

    // That time has passed today, but only just.
    let mut later = sample::origins().remove(0);
    later.next_look = Some("2026-12-26T18:03:00Z".into());
    let note = later.note(&clock()).0;
    assert!(note.ends_with(", next\u{a0}tomorrow\u{a0}at\u{a0}19:03"));
}

#[test]
fn a_source_says_how_it_is_connected() {
    let north = &sample::origins()[0];
    let (places, free) = north.places();
    assert_eq!(places, [("Ben".to_owned(), "Arrival, 4K".to_owned())]);
    assert_eq!((free, &*north.streams()), (1, "1 of 2 streams in use"));
    let facts = [
        ("Access", "Until 14 March 2027"),
        ("Address", "tv.example.org:8080"),
        ("People", "3 of 4 may watch"),
    ];
    let is = |(name, what): (&'static str, &str)| (name, what.to_owned());
    assert_eq!(north.facts(&clock(), Some(4)), facts.map(is));
    let mut shared = north.clone();
    shared.live = true;
    assert!(
        shared
            .facts(&clock(), Some(4))
            .contains(&is(("Live TV", "Comes from here too")))
    );
    let look = north.refresh.as_ref().unwrap();
    let facts = [
        ("When", "16:02, it took 2 minutes"),
        ("New", "120 titles, 14 of them came in"),
        ("Gone", "14 titles"),
        ("Unreadable", "3 titles"),
    ];
    assert_eq!(look.facts(&clock()), facts.map(is));
}

#[test]
fn a_source_says_what_it_brings() {
    let desk = at(0, Tab::Sources);
    let sources = &desk.console.sources;
    let shares = sources.shares();
    let first = &shares[0];
    let said = (&*first.name, first.taken.as_deref(), &*first.all);
    assert_eq!(said, ("New releases", Some("196"), "214"));
    assert_eq!(shares.len(), 10, "those with series are others");
    let overview = sources.overview.as_ref().unwrap();
    let watched = &overview.watched;
    assert_eq!(sources.often(watched), "41 times in 30 days, by 3 people");
    assert_eq!(watched.axis(&clock()), ["26 November", "10 December"]);
    let doubts = overview.unclear.iter().filter_map(|one| {
        let doubt = one.doubt.as_ref()?;
        let (fits, by) = doubt.hint();
        Some((one.title.clone(), doubt.say(false), format!("{fits} {by}")))
    });
    let doubts: Vec<_> = doubts.collect();
    let is = |title: &str, why: &str, hint: &str| {
        (title.to_owned(), why.to_owned(), hint.to_owned())
    };
    let why = "Two films have this title";
    assert_eq!(doubts[0], is("The Fall", why, "2006 fits its length"));
    let why = "No film of this title has its length";
    assert_eq!(doubts[3], is("Metropolis", why, "1:22 instead of 2:33"));
    let why = "Its name was cut short";
    assert_eq!(
        doubts[5],
        is("Wings of Desire", why, "1987 fits its length")
    );
    assert_eq!(
        doubts[7],
        is("Her", "Four films have this title", "Nothing to go by")
    );

    let people = desk.console.people.as_ref();
    let north = sources.open().unwrap();
    assert!(!sources.is_for_everybody(north));
    let people = sources.viewers(north, people, &clock()).into_iter();
    let people: Vec<_> =
        people.map(|one| (one.name, one.note, one.may)).collect();
    let is =
        |name: &str, note: &str, may| (name.to_owned(), note.to_owned(), may);
    let all = [
        is("Anna", "You", true),
        is("Ben", "Watches from here now", true),
        is("Clara", "Last watched from here on 18 December", true),
        is("Guest", "Has never watched from here", false),
    ];
    assert_eq!(people, all);
}

#[test]
fn whoever_begins_to_watch_is_counted_soon() {
    let mut desk = at(0, Tab::Sources);
    let sources = &mut desk.console.sources;
    let none = Watched {
        days: vec![0; 30],
        ..Watched::default()
    };
    assert_eq!(sources.often(&none), "Right now", "Ben watches");
    let later = |ms| Clock::new(sample::NOW + ms, 60);
    assert_eq!(sources.news(later(SOON)), []);
    let mut all = sample::origins();
    all[0].now.clear();
    assert_eq!(sources.hear_all(all), []);
    assert_eq!(sources.often(&none), "Not in the last 30 days");
    let asks = sources.news(later(SOON));
    assert!(asks.iter().any(|one| one.path.contains("/overview?")));
}

#[test]
fn what_is_on_its_way_does_not_stay_out() {
    let mut desk = at(0, Tab::Sources);
    let fates = |desk: &Desk| {
        let fates = desk.console.sources.fates().into_iter();
        let said = fates.map(|(_, words, some)| format!("{words}: {some}"));
        said.collect::<Vec<_>>()
    };
    let here = "In your libraries: 612";
    let films = [here, "Need a decision: 23", "Stay out: 11,705"];
    assert_eq!(fates(&desk), films);

    goes_on(&mut desk, Message::ShowSeries(true));
    let (here, unclear) = ("In your libraries: 87", "Need a decision: 0");
    let soon = "On their way: 54";
    assert_eq!(fates(&desk), [here, soon, unclear, "Stay out: 979"]);
    let shares = desk.console.sources.shares();
    let crime = shares.iter().find(|one| one.name == "Crime").unwrap();
    assert_eq!((crime.has, crime.soon), (52.0 / 310.0, 40.0 / 310.0));

    // An older server does not tell them apart.
    let overview = desk.console.sources.overview.as_mut().unwrap();
    (overview.films, overview.series) = (None, None);
    assert_eq!(fates(&desk), [here, unclear, "Stay out: 1,033"]);
}

#[test]
fn a_source_that_refuses_its_password_says_what_waits() {
    let desk = at(2, Tab::Sources);
    let sources = &desk.console.sources;
    let old = sources.open().unwrap();
    assert!(old.refuses_login() && old.looks().is_none());
    let fault = old.fault().unwrap();
    let title = "It refuses the user name and the password";
    assert_eq!(fault.title(), title);
    assert!(fault.advice(old.kind).ends_with("Enter them again."));
    let ended = origins::Trouble {
        code: "source-ended".into(),
        ..fault.clone()
    };
    let (provider, friend) = (origins::Kind::Xtream, origins::Kind::Peer);
    assert!(ended.advice(provider).starts_with("Renew it with your"));
    assert!(ended.advice(friend).starts_with("Ask its owner for a new"));
    let waits = sources.overview.as_ref().unwrap().waits.as_ref().unwrap();
    let (until, some) = old.waiting(waits);
    assert_eq!(until, "Waits until then");
    let words = "29 of its 41 films. The other 12 play from somewhere else";
    assert_eq!(some, words);
    let access = &old.facts(&clock(), None)[0].1;
    assert_eq!(access, "Until 2 June 2027, as it said last");
}

#[test]
fn what_waits_is_asked_for_as_soon_as_a_source_is_off() {
    let mut desk = at(0, Tab::Sources);
    let mut all = sample::origins();
    all[0].enabled = false;
    let sources = &mut desk.console.sources;
    let asks = sources.hear_all(all.clone());
    assert!(asks.iter().any(|one| one.path.contains("/overview?")));
    assert!(!sources.just_rests(), "what is known is from before");
    assert_eq!(sources.hear_all(all), [], "once is enough");
    let asks = asks.into_iter().map(Effect::Ask);
    sample::settle(&mut desk, asks.collect());
    assert!(desk.console.sources.just_rests(), "nothing waits for it");
}

#[test]
fn a_catalogue_says_where_every_title_stands() {
    let mut desk = at(0, Tab::Catalogue);
    let stands = |desk: &Desk, title: &str| {
        let sources = &desk.console.sources;
        let all = sources.catalogue.offers();
        let one = all.iter().find(|one| one.title == title).unwrap();
        sources.stands(one)
    };
    let is =
        |words: &str, mood, why: &str| (words.to_owned(), mood, why.to_owned());
    for (title, said) in [
        (
            "Annihilation",
            is("In Films", Mood::Busy, "Beside your own file"),
        ),
        ("Nosferatu", is("In Films", Mood::Busy, "")),
        ("Playtime", is("Stays out", Mood::Quiet, "In French")),
        (
            "The Fall",
            is("Which film?", Mood::Wrong, "Two films have this title"),
        ),
        ("Anora", is("You left it out", Mood::Quiet, "")),
    ] {
        assert_eq!(stands(&desk, title), said, "{title}");
    }
    let sources = &desk.console.sources;
    assert_eq!(sources.catalogue.numbers().unwrap().all, 12_340);
    assert_eq!(sources.catalogue.picked(), None);

    let act = |desk: &mut Desk, action| {
        goes_on(desk, Message::Catalogue(action));
    };
    act(&mut desk, catalogue::Action::Section(Some("2".into())));
    let ids: Vec<_> = {
        let all = desk.console.sources.catalogue.offers().iter();
        all.take(3).map(|one| one.id).collect()
    };
    for id in &ids {
        act(&mut desk, catalogue::Action::Tick(*id, true));
    }
    let picked = desk.console.sources.catalogue.picked().unwrap();
    assert_eq!(picked.title, "3 films chosen");
    assert_eq!(picked.all.as_deref(), Some("Choose all 1,840"));
    assert_eq!(picked.take, "Take 3 films");
    act(&mut desk, catalogue::Action::All);
    act(&mut desk, catalogue::Action::Tick(ids[0], false));
    let picked = desk.console.sources.catalogue.picked().unwrap();
    assert_eq!((&*picked.title, picked.all), ("1,839 films chosen", None));
    let only = crate::origins::Only::Doubtful;
    act(&mut desk, catalogue::Action::Only(Some(only)));
    let catalogue = &desk.console.sources.catalogue;
    assert_eq!(catalogue.picked(), None, "that was about everything else");
    assert!(catalogue.offers().iter().all(Offer::is_unclear));

    // Nor is the only one left that somebody did not want to choose.
    act(&mut desk, catalogue::Action::All);
    act(&mut desk, catalogue::Action::Tick(ids[0], false));
    goes_on(&mut desk, Message::Offers(Asked::newest(false)));
    assert_eq!(desk.console.sources.catalogue.picked(), None);
}

/// What the desk sends because of something in the catalogue.
fn sends(desk: &mut Desk, action: catalogue::Action) -> Vec<Request> {
    asks(desk.update(Message::Catalogue(action)))
}

fn asks(effects: Vec<Effect>) -> Vec<Request> {
    let all = effects.into_iter().filter_map(|effect| match effect {
        Effect::Ask(request) => Some(request),
        _ => None,
    });
    all.collect()
}

fn some_offers(desk: &Desk) -> [Uuid; 3] {
    let all = desk.console.sources.catalogue.offers();
    [0, 1, 2].map(|at| all[at].id)
}

/// The library that the films of a source go to.
fn films() -> Uuid {
    let mut all = sample::libraries().all.into_iter();
    all.find(|one| one.name == "Films").unwrap().id
}

/// Takes what somebody has ticked at a source without any rule. Returns what
/// says first where that goes.
fn takes_without_a_rule(desk: &mut Desk) -> Request {
    assert!(desk.console.sources.lacks_library());
    sends(desk, catalogue::Action::Into(films()));
    let take = catalogue::Action::Many(Some(true));
    let [rule] = sends(desk, take).try_into().expect("only the rule");
    assert!(rule.path.ends_with("/rules"), "{rule:?}");
    rule
}

/// The same for two titles together, and then for a third one. Returns all of
/// them.
fn takes_three() -> (Desk, [Uuid; 3], Request) {
    let mut desk = at(1, Tab::Catalogue);
    let ids = some_offers(&desk);
    for id in &ids[..2] {
        sends(&mut desk, catalogue::Action::Tick(*id, true));
    }
    let rule = takes_without_a_rule(&mut desk);
    let catalogue = &desk.console.sources.catalogue;
    assert!(catalogue.is_deciding(None), "its button waits");
    // Somebody presses it again, and takes another one meanwhile.
    let again = catalogue::Action::Many(Some(true));
    assert_eq!(sends(&mut desk, again), []);
    let other = catalogue::Action::Decide(ids[2], Some(true));
    assert_eq!(sends(&mut desk, other), []);
    (desk, ids, rule)
}

/// The rule is saved. Returns what the desk sends because of that.
fn saved(desk: &mut Desk, rule: &Request) -> Vec<Request> {
    let rules = rule.body.as_deref().unwrap();
    let rules: Vec<origins::Rule> = serde_json::from_str(rules).unwrap();
    assert_eq!((rules.len(), rules[0].library), (1, films()));
    let answer = Ok((200, sample::answer(&rules)));
    asks(desk.update(Message::Answered(rule.ask.clone(), answer)))
}

/// What is sent about several titles.
fn several(request: &Request) -> origins::Many {
    serde_json::from_str(request.body.as_deref().unwrap()).unwrap()
}

#[test]
fn decisions_wait_until_the_server_knows_where_titles_go() {
    let goes = |then: Vec<Request>, ids: &[Uuid; 3]| {
        let source = sample::origins()[1].id.to_string();
        let [two, one] = then.as_slice() else {
            panic!("{then:?}")
        };
        let many = several(two);
        assert_eq!((many.offers, many.take), (ids[..2].into(), Some(true)));
        assert!(two.path.contains(&source), "{}", two.path);
        assert!(one.path.ends_with(&ids[2].to_string()), "{}", one.path);
    };
    let (mut desk, ids, rule) = takes_three();
    goes(saved(&mut desk, &rule), &ids);

    // Whoever goes on to another source meanwhile has decided all the same.
    let (mut desk, ids, rule) = takes_three();
    let north = sample::origins()[0].id;
    goes_on(&mut desk, Message::OpenSource(north, Tab::Catalogue));
    goes(saved(&mut desk, &rule), &ids);
    let catalogue = &desk.console.sources.catalogue;
    assert!(!catalogue.is_deciding(None), "that is about another source");

    // Without a library, nothing can go there.
    let (mut desk, ids, rule) = takes_three();
    let why = r#"{"error":{"message":"There is no such library"}}"#;
    let refused = Ok((422, why.to_owned()));
    assert_eq!(asks(desk.update(Message::Answered(rule.ask, refused))), []);
    let catalogue = &desk.console.sources.catalogue;
    let busy = [None, Some(ids[2])].map(|one| catalogue.is_deciding(one));
    assert_eq!(busy, [false, false], "somebody can try that again");
    let said = &desk.console.notices().last().unwrap().text;
    assert_eq!(said, "There is no such library.");
}

#[test]
fn all_that_no_rule_takes_can_be_taken_together() {
    let begin = || {
        let mut desk = at(1, Tab::Catalogue);
        let why = catalogue::Action::Why(Some(Why::NoRule));
        goes_on(&mut desk, Message::Catalogue(why));
        sends(&mut desk, catalogue::Action::All);
        desk
    };
    // By then there is a rule. It is about none of their sections.
    let mut desk = begin();
    let rule = takes_without_a_rule(&mut desk);
    let [all] = saved(&mut desk, &rule).try_into().expect("only the titles");
    let all = several(&all);
    assert_eq!(all.all.unwrap().why, Some(Why::Section));
    assert_eq!(all.take, Some(true));

    // To leave them out takes no rule.
    let out = catalogue::Action::Many(Some(false));
    let [all] = sends(&mut begin(), out)
        .try_into()
        .expect("only the titles");
    assert_eq!(several(&all).all.unwrap().why, Some(Why::NoRule));
}

#[test]
fn whatever_somebody_decides_is_counted_at_once() {
    let mut desk = at(0, Tab::Catalogue);
    let [one, other, _] = some_offers(&desk);
    let counts = |desk: &mut Desk, sent: &Request, answer| {
        let answer = Message::Answered(sent.ask.clone(), answer);
        let asked = asks(desk.update(answer));
        asked.iter().any(|one| one.path.contains("/numbers?"))
    };
    let take = catalogue::Action::Decide(one, Some(true));
    let sent = sends(&mut desk, take.clone()).remove(0);
    let why = r#"{"error":{"message":"It is gone"}}"#.to_owned();
    assert!(!counts(&mut desk, &sent, Ok((404, why))), "nothing is new");
    let sent = sends(&mut desk, take).remove(0);
    assert!(counts(&mut desk, &sent, Ok((204, String::new()))));

    sends(&mut desk, catalogue::Action::Tick(other, true));
    let out = catalogue::Action::Many(Some(false));
    let sent = sends(&mut desk, out).remove(0);
    let decided = Ok((200, sample::answer(&Decided { titles: 1 })));
    assert!(counts(&mut desk, &sent, decided));
}

#[test]
fn what_somebody_chooses_meanwhile_stays_chosen() {
    let mut desk = at(0, Tab::Catalogue);
    let [one, other, _] = some_offers(&desk);
    sends(&mut desk, catalogue::Action::Tick(one, true));
    let out = catalogue::Action::Many(Some(false));
    let sent = sends(&mut desk, out).remove(0);
    sends(&mut desk, catalogue::Action::Tick(other, true));
    let decided = Ok((200, sample::answer(&Decided { titles: 1 })));
    desk.update(Message::Answered(sent.ask, decided));
    let catalogue = &desk.console.sources.catalogue;
    let picked = [one, other].map(|id| catalogue.is_picked(id));
    assert_eq!(picked, [false, true]);
    let take = |id| {
        let mut all = catalogue.offers().iter();
        all.find(|one| one.id == id).unwrap().take
    };
    assert_eq!((take(one), take(other)), (Some(false), None));
}

#[test]
fn a_title_is_found_by_the_name_that_its_source_uses() {
    let title = origins::Title {
        title: "Mission: Impossible".into(),
        ..origins::Title::default()
    };
    let words = |title: &_| Asked::like(title).words;
    assert_eq!(words(&title).as_deref(), Some("Mission: Impossible"));
    let listed = origins::Title {
        listed: Some("Mission Impossible".into()),
        ..title
    };
    assert_eq!(words(&listed).as_deref(), Some("Mission Impossible"));
}

#[test]
fn a_title_says_why_it_is_there_and_what_plays_it() {
    let mut desk = at(0, Tab::Catalogue);
    let look = |desk: &mut Desk, title: &str| {
        let all = desk.console.sources.catalogue.offers().iter();
        let id = all.clone().find(|one| one.title == title).unwrap().id;
        goes_on(desk, Message::Look(crate::desk::Subject::Offer(id)));
        desk.console.sources.looked().unwrap()
    };
    let one = look(&mut desk, "Annihilation");
    assert_eq!(one.line, "2018 \u{b7} 1:55 \u{b7} Alex Garland");
    assert_eq!(one.stands, "It is in Films");
    let why = "The rule for New releases and 4K films takes it.";
    assert_eq!(one.why, why);
    let ways: Vec<_> = one.ways.iter().map(|way| (way.note, way.on)).collect();
    assert_eq!(ways, [("In", true), ("", false), ("", false)]);
    let editions: Vec<_> = one.editions.iter().map(|one| &*one.name).collect();
    let names = ["1080p, German and English", "4K HDR, German"];
    assert_eq!(editions, names);
    let own = (true, "Your own file, in Films".to_owned());
    let (is_own, name, note) = one.editions[0].sources[0].clone();
    assert_eq!((is_own, name), own);
    assert_eq!(note.as_deref(), Some("plays first"));

    let one = look(&mut desk, "Playtime");
    assert_eq!(one.stands, "It stays out");
    assert_eq!(one.why, "It is in French, which no rule takes.");
    let one = look(&mut desk, "Solaris");
    assert!(one.asks[0] == "Which one is it?" && one.ways.is_empty());
    let why = "Two films have this title. It stays out until you say which \
               one it is.";
    assert_eq!((&*one.stands, &*one.why), ("Which film is it?", why));

    // It is not one of the series that somebody looks at next.
    let series = catalogue::Action::Series(true);
    goes_on(&mut desk, Message::Catalogue(series));
    assert_eq!(desk.console.sources.looked().map(|one| one.line), None);
}

#[test]
fn rules_say_what_they_bring_and_what_a_change_does() {
    let mut desk = at(0, Tab::Taking);
    let laws = |desk: &Desk| {
        let all = desk.console.sources.laws().into_iter();
        all.map(|one| (one.name, one.words, one.count.unwrap_or_default()))
            .collect::<Vec<_>>()
    };
    let is = |(name, words, count): (&str, &str, &str)| {
        (name.to_owned(), words.to_owned(), count.to_owned())
    };
    let words = "At least 720p, spoken in German or English";
    let all = [
        ("New releases and 4K films", words, "508 films"),
        ("Kids", "Any picture, spoken in German", "96 films"),
        ("Crime and Kids", words, "87 series"),
    ];
    assert_eq!(laws(&desk), all.map(is));
    let rules = &desk.console.sources.rules;
    assert_eq!(rules.brings(), "They bring 691 titles");
    let picks = ("8 films".to_owned(), Some("14 left out".to_owned()));
    assert_eq!(rules.picks(), Some(picks));
    let (all, why) = rules.out().unwrap();
    assert_eq!(all, "11,705 films now");
    let why: Vec<_> = why.iter().map(|one| (&*one.name, one.count)).collect();
    let reasons = [
        ("In sections that no rule takes", 9_638),
        ("Spoken in another language", 1_731),
        ("Tells no language", 318),
        ("You left it out", 14),
        ("The picture is too small", 4),
    ];
    assert_eq!(why, reasons);
    assert_eq!(desk.console.sources.bar(), None);
    let happens = |desk: &Desk| {
        let all = desk.console.sources.rules.happens().into_iter();
        all.map(|one| (one.name, one.count)).collect::<Vec<_>>()
    };
    let all = [("In your libraries", 612), ("Need a decision", 23)];
    assert_eq!(happens(&desk), all);

    edits(
        &mut desk,
        [Edit::Section("4".into(), true), Edit::Height(Some(1_080))],
    );
    let all = [
        ("Come in", 214),
        ("Leave", 31),
        ("Stay", 581),
        ("Need a decision", 11),
    ];
    assert_eq!(happens(&desk), all);
    let sources = &desk.console.sources;
    assert_eq!(sources.rules.titles()[0].title, "Moonlight");
    let bar = sources.bar().unwrap();
    assert_eq!(bar.title, "2 changes not applied yet");
    assert_eq!(bar.note, "214 films come in and 31 leave.");
    let law = sources.laws().remove(0);
    assert_eq!(law.name, "New releases, 4K films and Drama");
    assert_eq!(law.draft.as_deref(), Some("2 changes not applied yet"));
    let form = sources.form().unwrap();
    assert_eq!(form.title, "Rule for films");
    assert_eq!(form.notes.sections.as_deref(), Some("Drama added"));
    assert_eq!(form.notes.height.as_deref(), Some("Was 720p"));
    let drama = &form.sections[3];
    assert!(drama.on && drama.is_new && form.has_search);
    let spoken: Vec<_> = form.languages.iter().map(|one| &*one.name).collect();
    let all = [
        "English", "German", "French", "Japanese", "Turkish", "Italian",
    ];
    assert_eq!((spoken, form.more), (all.to_vec(), 1));
    assert_eq!(form.libraries.len(), 2, "no series go to the others");

    // Whoever takes that back is where they were.
    edits(
        &mut desk,
        [Edit::Section("4".into(), false), Edit::Height(Some(720))],
    );
    assert_eq!(desk.console.sources.bar(), None);
}

#[test]
fn rules_are_applied_together() {
    let mut desk = at(0, Tab::Taking);
    edits(&mut desk, [Edit::Height(Some(1_080))]);
    let effects = desk.update(Message::Taking(rules::Action::Remove(1)));
    sample::settle(&mut desk, effects);
    let bar = desk.console.sources.bar().unwrap();
    assert_eq!(bar.title, "2 changes not applied yet");
    let save = desk.update(Message::Taking(rules::Action::Save));
    let [crate::desk::Effect::Ask(save)] = save.as_slice() else {
        panic!("{save:?}")
    };
    assert_eq!(save.method, Method::Put);
    let sent: Vec<origins::Rule> =
        serde_json::from_str(save.body.as_deref().unwrap()).unwrap();
    let heights = sent.iter().map(|one| one.min_height);
    assert_eq!(heights.collect::<Vec<_>>(), [Some(1_080), Some(720)]);
    let more = Message::Taking(rules::Action::Add);
    assert_eq!(desk.update(more).len(), 0, "they are on their way");
    let answer = Ok((200, sample::answer(&sent)));
    desk.update(Message::Answered(save.ask.clone(), answer));
    assert_eq!(desk.console.sources.bar(), None);
    assert_eq!(desk.console.sources.laws().len(), 2);
}

#[test]
fn a_new_source_asks_what_should_come_in() {
    let mut desk = at(1, Tab::Sources);
    let first = |desk: &Desk| {
        let bar = desk.console.sources.first();
        (bar.title, bar.note, bar.can_save)
    };
    let is =
        |title: &str, note: &str, can| (title.to_owned(), note.to_owned(), can);
    let nothing = is(
        "Nothing is chosen yet",
        "Nothing comes in until you choose.",
        false,
    );
    assert_eq!(first(&desk), nothing);
    edits(
        &mut desk,
        [
            Edit::Section("1".into(), true),
            Edit::Section("2".into(), true),
        ],
    );
    let note = "Choose the library that films go to.";
    assert_eq!(first(&desk), is("2 sections chosen", note, false));
    let mut all = sample::libraries().all.into_iter();
    let films = all.find(|one| one.name == "Films").unwrap().id;
    edits(&mut desk, [Edit::Library(films)]);
    let note = "802 films would come into Films so far.";
    assert_eq!(first(&desk), is("2 sections chosen", note, true));
    let sources = &desk.console.sources;
    assert_eq!(sources.rules.would_come().as_deref(), Some("802 films"));
    assert!(!sources.rules.titles().is_empty());
}
