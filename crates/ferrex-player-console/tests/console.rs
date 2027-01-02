//! The console in a window without a window: fed with answers as a server
//! gives them, pressed like a person would, and drawn page by page.
//!
//! Set `FERREX_CONSOLE_PICTURES` to a folder to keep what was drawn, and
//! `FERREX_CONSOLE_ART` to one with pictures, whose names are the numbers of
//! what they are of, to see them there.

use ferrex_console::{
    access::Access,
    activity,
    ask::{Answer, Ask},
    clock::Clock,
    connections::{
        Connections, Part,
        draft::{Blank, Edit as Fill, Way},
    },
    desk::{self, Message as Do, Place, Subject, Tab},
    libraries::Edit as Change,
    origins::{OVERVIEW, Waits},
    page::{MENU, Page},
    people::Edit,
    question::Question,
    sample::{
        NOW, answer, changes, connections, coverage, cut_off, devices, history,
        jobs, key, libraries, news, offers, only_people, only_reads, origins,
        overview, people, place, poster, reply, settings, shares, statistics,
        unclear,
    },
    sharing::draft as share,
    sources::{catalogue, draft, rules, viewers::Who},
};
use ferrex_player_console::{Effect, Message, Window};
use ferrex_player_kit::{Kit, Panes, Type, focus, prose_height};
use ferrex_settings::Value;
use iced::{
    Event, Point, Size,
    advanced::widget::Id,
    keyboard::{Key, Modifiers, key::Named},
    mouse,
    widget::image::Handle,
};
use iced_test::{
    core::clipboard,
    runtime::{UserInterface, user_interface::Cache},
};
use serde::Serialize;
use std::{collections::HashSet, path::PathBuf};
use uuid::Uuid;

#[path = "../../ferrex-player-kit/tests/stage/mod.rs"]
mod stage;
use stage::{
    Stage,
    walk::{Keyboard, Walk},
};

const BACKUP: &str = "ferrex-20261224-030000-schedule.tar";

/// The usual size of the text, and the largest one that all of it is made for.
const USUAL: f32 = 1.0;
const LARGE: f32 = 1.5;

fn ok(data: &impl Serialize) -> Answer {
    Ok((200, answer(data)))
}

/// A console that has not heard anything yet.
fn window(access: Access) -> Window {
    let place = Place {
        server: "Attic".into(),
        person: "Anna".into(),
    };
    Window::new(place, access, Panes::default())
}

/// A console that has heard from its server.
fn desk() -> Window {
    let mut desk = window(Access::all());
    for message in news() {
        act(&mut desk, message);
    }
    if let Some(folder) = std::env::var_os("FERREX_CONSOLE_ART") {
        for file in std::fs::read_dir(folder).unwrap() {
            let file = file.unwrap().path();
            let name = file.file_stem().and_then(|name| name.to_str());
            let Some(number) = name.and_then(|name| name.parse().ok()) else {
                continue;
            };
            let picture = Handle::from_bytes(std::fs::read(file).unwrap());
            let wide = activity::picture(Uuid::from_u128(number));
            for address in [poster(number), wide] {
                desk.update(Message::Picture(address, picture.clone()));
            }
        }
    }
    desk
}

/// Does something on the desk, and returns what it asks for.
fn act(window: &mut Window, message: Do) -> Vec<desk::Effect> {
    let effects = window.update(Message::Desk(message));
    let effects = effects.into_iter().filter_map(|effect| match effect {
        Effect::Desk(effect) => Some(effect),
        Effect::KeepPanes(_) => None,
    });
    effects.collect()
}

/// Has the server answer what the desk asks, and what it asks because of
/// that. It never asks for what the account may not do.
fn settle(window: &mut Window, mut effects: Vec<desk::Effect>) {
    while let Some(effect) = effects.pop() {
        let desk::Effect::Ask(request) = effect else {
            continue;
        };
        let (method, path) = (request.method, &request.path);
        assert!(window.console.access.allows(method, path), "{path}");
        if let Some(answer) = reply(&request) {
            effects.extend(act(window, Do::Answered(request.ask, answer)));
        }
    }
}

/// Does something, and waits until the server has answered.
fn go(window: &mut Window, message: Do) {
    let effects = act(window, message);
    settle(window, effects);
}

/// Every page as somebody finds it who uses it.
fn tour(kit: Kit, mut show: impl FnMut(&str, &Window, &Kit, Size)) {
    let usual = Size::new(1440.0, 900.0);
    let mut desk = desk();
    show("overview", &desk, &kit, usual);
    show("overview-wide", &desk, &kit, Size::new(2560.0, 1080.0));
    show("overview-small", &desk, &kit, Size::new(900.0, 640.0));

    act(&mut desk, Do::Look(Subject::Stream(key(2))));
    assert_eq!(desk.page(), Page::Activity, "a tile leads to its details");
    show("activity", &desk, &kit, usual);
    show("activity-small", &desk, &kit, Size::new(900.0, 640.0));
    let stop = Question::Stop {
        key: key(2),
        person: "Ben".into(),
        title: "Spirited Away".into(),
    };
    act(&mut desk, Do::Ask(stop));
    show("activity-question", &desk, &kit, usual);
    act(&mut desk, Do::No);
    act(&mut desk, Do::Tab(Tab::Statistics));
    act(&mut desk, Do::Answered(Ask::Statistics, ok(&statistics())));
    show("statistics", &desk, &kit, Size::new(1440.0, 1100.0));
    let effects = act(&mut desk, Do::Tab(Tab::History));
    show("history-asking", &desk, &kit, usual);
    let ask = effects.into_iter().find_map(|effect| match effect {
        desk::Effect::Ask(one) if matches!(one.ask, Ask::Viewing(_)) => {
            Some(one.ask)
        }
        _ => None,
    });
    act(&mut desk, Do::Answered(ask.unwrap(), ok(&history())));
    desk.update(Message::Strip);
    show("history-and-log", &desk, &kit, usual);
    desk.update(Message::Strip);

    let failed = jobs().failed.remove(0).which;
    act(&mut desk, Do::Open(Page::Jobs));
    act(&mut desk, Do::Look(Subject::Failure(failed)));
    show("jobs", &desk, &kit, usual);

    act(&mut desk, Do::Open(Page::Log));
    act(&mut desk, Do::Look(Subject::Line(238)));
    show("log", &desk, &kit, usual);

    act(&mut desk, Do::Open(Page::Backups));
    act(&mut desk, Do::Look(Subject::Backup(BACKUP.into())));
    show("backups", &desk, &kit, usual);

    let shelves = libraries().all;
    act(&mut desk, Do::Look(Subject::Library(shelves[1].id)));
    assert_eq!(desk.page(), Page::Libraries, "a tile leads to its details");
    show("libraries", &desk, &kit, usual);
    show("libraries-small", &desk, &kit, Size::new(900.0, 640.0));
    act(&mut desk, Do::Look(Subject::Library(shelves[2].id)));
    show("libraries-trouble", &desk, &kit, usual);
    let mut of_a_source = libraries();
    let first = &mut of_a_source.all[0];
    (first.bytes, first.scan, first.ended) = (0, None, Vec::new());
    first.folders.clear();
    act(&mut desk, Do::Answered(Ask::Libraries, ok(&of_a_source)));
    act(&mut desk, Do::Look(Subject::Library(shelves[0].id)));
    show("libraries-without-folder", &desk, &kit, usual);
    act(&mut desk, Do::Answered(Ask::Libraries, ok(&libraries())));
    act(&mut desk, Do::WriteLibrary(None));
    let begin = Ask::Folders(String::new());
    act(&mut desk, Do::Answered(begin, ok(&place())));
    show("libraries-from-sources", &desk, &kit, usual);
    act(
        &mut desk,
        Do::EditLibrary(Change::Take("/mnt/media/Films".into())),
    );
    act(&mut desk, Do::LookInto(None));
    let again = Ask::Folders(String::new());
    act(&mut desk, Do::Answered(again, ok(&place())));
    show("libraries-new", &desk, &kit, usual);
    act(&mut desk, Do::EditLibrary(Change::Regular(false)));
    act(&mut desk, Do::Tab(Tab::Scanning));
    show("libraries-question", &desk, &kit, usual);
    act(&mut desk, Do::Yes);
    act(
        &mut desk,
        Do::Type("scanning.watch.every".into(), "5".into()),
    );
    let history = Ask::History("scanning.watch.every".into());
    act(&mut desk, Do::Answered(history, ok(&Vec::<()>::new())));
    show("libraries-scanning", &desk, &kit, usual);

    let effects = act(&mut desk, Do::Open(Page::Review));
    settle(&mut desk, effects);
    show("review", &desk, &kit, usual);
    show("review-small", &desk, &kit, Size::new(900.0, 640.0));
    let effects = act(&mut desk, Do::Pick("export".into()));
    settle(&mut desk, effects);
    show("review-nothing", &desk, &kit, usual);
    for also in ["himmel", "the-fall"] {
        act(&mut desk, Do::Also(also.into()));
    }
    show("review-together", &desk, &kit, usual);

    {
        use ferrex_console::{
            review::markers::{Action, Field},
            sample::{marker_file, reported_marker_file},
        };
        let mut editor = self::desk();
        go(&mut editor, Do::Open(Page::PlaybackMarkers));
        show("markers-library", &editor, &kit, usual);
        show(
            "markers-library-small",
            &editor,
            &kit,
            Size::new(900.0, 640.0),
        );
        go(&mut editor, Do::MarkerReview(Action::Pause(true)));
        assert!(editor.console.review.markers.scan_status().unwrap().paused);
        show("markers-paused", &editor, &kit, usual);
        go(&mut editor, Do::MarkerReview(Action::Pause(false)));
        assert!(!editor.console.review.markers.scan_status().unwrap().paused);
        go(
            &mut editor,
            Do::MarkerReview(Action::Select(reported_marker_file().file_id)),
        );
        show("markers-reports", &editor, &kit, usual);
        go(&mut editor, Do::MarkerReview(Action::DismissReports));
        show("markers-dismissal", &editor, &kit, usual);
        go(&mut editor, Do::MarkerReview(Action::Cancel));
        go(
            &mut editor,
            Do::MarkerReview(Action::Select(marker_file().file_id)),
        );
        show("markers-file", &editor, &kit, usual);
        show("markers-small", &editor, &kit, Size::new(900.0, 640.0));
        go(
            &mut editor,
            Do::MarkerReview(Action::Audition(Field::Start(0))),
        );
        assert!(editor.console.review.markers.edge().is_some());
        show("markers-boundary", &editor, &kit, Size::new(1440.0, 1550.0));

        let series = ferrex_console::sample::marker_series();
        go(
            &mut editor,
            Do::MarkerReview(Action::Open(series.library_id)),
        );
        go(
            &mut editor,
            Do::MarkerReview(Action::Select(series.files[0].file_id)),
        );
        show("markers-season", &editor, &kit, Size::new(900.0, 640.0));
        go(
            &mut editor,
            Do::MarkerReview(Action::Season(
                ferrex_console::review::markers::ScanMarkers::Analyze,
            )),
        );
        show("markers-season-confirm", &editor, &kit, usual);
    }

    act(&mut desk, Do::Open(Page::AllSettings));
    act(&mut desk, Do::Section("sign_in".into()));
    show("settings", &desk, &kit, usual);
    act(&mut desk, Do::Search("time".into()));
    show("search", &desk, &kit, usual);

    act(&mut desk, Do::Open(Page::Playback));
    let phone = devices()[1].id.to_string();
    act(&mut desk, Do::Look(Subject::Device(phone.clone())));
    act(
        &mut desk,
        Do::Answered(Ask::Coverage(phone), ok(&coverage())),
    );
    show("playback", &desk, &kit, usual);

    act(&mut desk, Do::Open(Page::People));
    let anna = people().accounts.remove(0).id;
    act(&mut desk, Do::Look(Subject::Account(anna)));
    show("people", &desk, &kit, usual);
    let tall = Size::new(1440.0, 1800.0);
    let clara = people().accounts.remove(2).id;
    act(&mut desk, Do::Look(Subject::Account(clara)));
    show("people-rights", &desk, &kit, usual);
    act(&mut desk, Do::AllRights(true));
    show("people-rights-all", &desk, &kit, tall);
    act(&mut desk, Do::WriteAccount(Some(clara)));
    let password = Edit::Password("secret words".into());
    for edit in [password, Edit::Active(false)] {
        act(&mut desk, Do::EditAccount(edit));
    }
    show("people-change", &desk, &kit, tall);
    act(&mut desk, Do::AllRights(false));
    act(&mut desk, Do::WriteAccount(None));
    act(&mut desk, Do::Yes);
    act(&mut desk, Do::EditAccount(Edit::Name("Dora".into())));
    act(&mut desk, Do::EditAccount(Edit::Everything(false)));
    show("people-new", &desk, &kit, usual);
    act(&mut desk, Do::Tab(Tab::Rules));
    act(&mut desk, Do::Yes);
    show("people-rules", &desk, &kit, usual);
    act(&mut desk, Do::Tab(Tab::Changes));
    act(&mut desk, Do::Answered(Ask::Changes(1), ok(&changes())));
    let first = changes().changes.remove(0).id;
    act(&mut desk, Do::Look(Subject::Change(first)));
    show("people-changes", &desk, &kit, usual);

    let tall = Size::new(1440.0, 1100.0);
    act(&mut desk, Do::Open(Page::Connections));
    show("connections", &desk, &kit, usual);
    show("connections-small", &desk, &kit, Size::new(900.0, 640.0));
    for (at, name) in [(1, "connections-program"), (2, "connections-by-hand")] {
        let id = connections().programs[at].id.clone();
        act(&mut desk, Do::Look(Subject::Connection(Part::Program, id)));
        show(name, &desk, &kit, usual);
    }
    act(&mut desk, Do::Connect(Part::Program));
    go(&mut desk, Do::EditConnection(Fill::Way(Way::Hand)));
    act(&mut desk, typed(Blank::Name, "TV recorder"));
    show("connections-name", &desk, &kit, usual);
    go(&mut desk, Do::SaveConnection);
    show("connections-address", &desk, &kit, usual);
    act(&mut desk, Do::Close);
    act(&mut desk, Do::Connect(Part::Program));
    act(&mut desk, typed(Blank::Address, "http://nas:8080"));
    act(&mut desk, typed(Blank::Key, "0123456789abcdef"));
    show("connections-new", &desk, &kit, usual);
    let effects = act(&mut desk, Do::TryDraft);
    settle(&mut desk, effects);
    show("connections-found", &desk, &kit, tall);
    is_cut_off(&mut desk);
    show("connections-cut-off", &desk, &kit, tall);
    show(
        "connections-cut-off-small",
        &desk,
        &kit,
        Size::new(900.0, 640.0),
    );
    let family = connections().targets[1].id.clone();
    act(
        &mut desk,
        Do::Look(Subject::Connection(Part::Target, family)),
    );
    act(&mut desk, Do::Yes);
    show("connections-messages", &desk, &kit, usual);
    act(&mut desk, Do::Connect(Part::Target));
    act(
        &mut desk,
        typed(Blank::Address, "https://ntfy.sh/attic-8Fq2v"),
    );
    let refused = r#"{"error":{"message":"It does not accept the token"}}"#;
    let refused = Ok((422, refused.to_owned()));
    let effects = act(&mut desk, Do::TryDraft);
    let [desk::Effect::Ask(test)] = effects.as_slice() else {
        panic!()
    };
    act(&mut desk, Do::Answered(test.ask.clone(), refused));
    show("connections-place", &desk, &kit, tall);
    act(&mut desk, Do::Tab(Tab::Keys));
    act(&mut desk, Do::Yes);
    act(&mut desk, Do::Connect(Part::Key));
    act(&mut desk, typed(Blank::Name, "Homepage"));
    show("connections-key", &desk, &kit, usual);
    let effects = act(&mut desk, Do::SaveConnection);
    settle(&mut desk, effects);
    show("connections-key-made", &desk, &kit, usual);
    act(&mut desk, Do::Close);
    let nothing = ok(&Connections::default());
    act(&mut desk, Do::Answered(Ask::Connections, nothing));
    show("connections-first", &desk, &kit, usual);

    with_others(&mut desk, &kit, &mut show);

    for page in [Page::Metadata, Page::Network] {
        act(&mut desk, Do::Open(page));
        show(page.name(), &desk, &kit, usual);
    }
}

/// Sources and shares, from the list to the end of what can be done there,
/// and the titles of sources that nobody can be sure about.
fn with_others(
    desk: &mut Window,
    kit: &Kit,
    show: &mut impl FnMut(&str, &Window, &Kit, Size),
) {
    let small = ("-small", Size::new(900.0, 640.0));
    let wide = ("-wide", Size::new(3440.0, 1440.0));
    let (small, all) = ([small], [small, wide]);
    let mut show = |name: &str, desk: &Window, also: &[(&str, Size)]| {
        show(name, desk, kit, Size::new(1440.0, 900.0));
        for (end, size) in also {
            show(&format!("{name}{end}"), desk, kit, *size);
        }
    };
    let [north, shelf, old, berg] = [0, 1, 2, 3].map(|at| origins()[at].id);
    go(desk, Do::Open(Page::Sources));
    go(desk, Do::OpenSource(north, Tab::Sources));
    show("source", desk, &all);
    go(desk, Do::ShowSeries(true));
    show("source-series", desk, &[wide]);
    go(desk, Do::ShowSeries(false));
    let mut off = origins();
    off[0].enabled = false;
    let mut resting = overview(north);
    resting.waits = Some(Waits {
        films: 549,
        series: 87,
        titles: resting.newest.clone(),
    });
    let about = OVERVIEW.replace("{id}", &north.to_string());
    for effect in act(desk, Do::Answered(Ask::Sources, ok(&off))) {
        match effect {
            desk::Effect::Ask(request) if request.path.starts_with(&about) => {
                act(desk, Do::Answered(request.ask, ok(&resting)));
            }
            other => settle(desk, vec![other]),
        }
    }
    let told = desk.console.sources.overview.as_ref().unwrap();
    assert!(told.waits.is_some(), "its films wait until it is on again");
    show("source-off", desk, &small);
    go(desk, Do::Answered(Ask::Sources, ok(&origins())));

    go(desk, Do::OpenSource(north, Tab::Catalogue));
    show("source-catalogue", desk, &all);
    let titles = offers(north);
    for one in &titles[..3] {
        let tick = catalogue::Action::Tick(one.id, true);
        act(desk, Do::Catalogue(tick));
    }
    show("source-chosen", desk, &small);
    act(desk, Do::Catalogue(catalogue::Action::Clear));
    let first = titles.iter().find(|one| one.title == "Annihilation");
    let clear = first.unwrap().id;
    go(desk, Do::Look(Subject::Offer(clear)));
    show("source-title", desk, &all);
    // It can still be another film than the one it counts as.
    go(desk, Do::Unclear(Some(north), Some(clear)));
    let other = desk.console.review.titles()[1].tmdb;
    act(desk, Do::ChooseTitle(other));
    show("review-source-clear", desk, &small);
    go(desk, Do::Unclear(None, None));
    show("review-source", desk, &all);
    act(desk, Do::Also(unclear()[1].id.to_string()));
    show("review-source-together", desk, &[]);

    let rule = |edit| Do::Taking(rules::Action::Edit(0, edit));
    go(desk, Do::OpenSource(north, Tab::Taking));
    show("source-rules", desk, &all);
    go(desk, rule(rules::Edit::Section("4".into(), true)));
    go(desk, rule(rules::Edit::Height(Some(1_080))));
    show("source-rules-changed", desk, &all);
    go(desk, Do::Taking(rules::Action::Whole(true)));
    show("source-rules-whole", desk, &[]);
    go(desk, Do::Taking(rules::Action::Discard));
    go(desk, Do::OpenSource(north, Tab::Viewers));
    show("source-viewers", desk, &small);
    go(desk, Do::WriteSource(Some(north)));
    show("source-change", desk, &small);
    go(desk, Do::Close);
    go(desk, Do::OpenSource(old, Tab::Sources));
    show("source-refused", desk, &all);

    act(desk, Do::WriteSource(None));
    for (blank, text) in [
        (draft::Blank::Address, "http://tv.example.org:8080"),
        (draft::Blank::User, "anna"),
        (draft::Blank::Password, "open sesame"),
    ] {
        act(desk, Do::EditSource(draft::Edit(blank, text.into())));
    }
    go(desk, Do::TrySource);
    show("source-new", desk, &small);
    go(desk, Do::Close);
    // No rule says yet where its titles go, so somebody does.
    go(desk, Do::OpenSource(shelf, Tab::Catalogue));
    let some = desk.console.sources.catalogue.offers().iter().take(3);
    for id in some.map(|one| one.id).collect::<Vec<_>>() {
        act(desk, Do::Catalogue(catalogue::Action::Tick(id, true)));
    }
    show("source-chosen-into", desk, &all);
    act(desk, Do::Catalogue(catalogue::Action::Clear));
    go(desk, Do::OpenSource(shelf, Tab::Sources));
    show("source-first-empty", desk, &[]);
    for section in ["1", "4"] {
        go(desk, rule(rules::Edit::Section(section.into(), true)));
    }
    let films = libraries().all.into_iter().find(|one| one.name == "Films");
    go(desk, rule(rules::Edit::Library(films.unwrap().id)));
    show("source-first", desk, &all);
    go(desk, Do::Taking(rules::Action::Discard));
    act(desk, Do::JoinServer);
    show("friend-new", desk, &small);
    go(desk, Do::Close);
    go(desk, Do::OpenSource(berg, Tab::Sources));
    show("friend", desk, &small);

    let [mira, theo, dana, ended] = [0, 1, 2, 3].map(|at| shares()[at].id);
    go(desk, Do::OpenShare(mira, Tab::Shared));
    show("share", desk, &all);
    act(desk, Do::Ask(shares()[0].end()));
    show("share-end", desk, &small);
    act(desk, Do::No);
    go(desk, Do::OpenShare(mira, Tab::Given));
    show("share-given", desk, &all);
    go(desk, Do::EditShare(share::Edit::Height(None)));
    act(desk, Do::EditShare(share::Edit::Find("he".into())));
    go(desk, Do::FindToShare);
    show("share-change", desk, &small);
    go(desk, Do::Close);
    go(desk, Do::OpenShare(theo, Tab::Shared));
    show("share-asks", desk, &small);
    go(desk, Do::OpenShare(dana, Tab::Shared));
    show("share-invited", desk, &[]);
    go(desk, Do::OpenShare(ended, Tab::Shared));
    show("share-over", desk, &[]);
    go(desk, Do::WriteShare(None));
    for edit in [
        share::Edit::Text(share::Blank::Name, "Dana".into()),
        share::Edit::Library(libraries().all[0].id, true),
    ] {
        go(desk, Do::EditShare(edit));
    }
    show("share-new", desk, &small);
    go(desk, Do::SaveShare);
    show("share-link", desk, &small);
    go(desk, Do::Close);

    go(desk, Do::Open(Page::Sources));
    for ask in [Ask::Sources, Ask::Shares] {
        act(desk, Do::Answered(ask, ok(&Vec::<()>::new())));
    }
    show("sources-none", desk, &all);
}

/// Something that a part of a page explains.
fn something(page: Page, tab: Tab) -> Option<Subject> {
    Some(match (page, tab) {
        (Page::Activity, Tab::Now) => Subject::Stream(key(2)),
        (Page::Jobs, _) => Subject::Failure(jobs().failed.remove(0).which),
        (Page::Log, _) => Subject::Line(238),
        (Page::Backups, _) => Subject::Backup(BACKUP.into()),
        (Page::Playback, _) => Subject::Device(devices()[1].id.to_string()),
        (Page::Libraries, Tab::Scanning) => {
            Subject::Setting("scanning.watch.every".into())
        }
        (Page::People, Tab::Accounts) => {
            Subject::Account(people().accounts.remove(2).id)
        }
        (Page::People, Tab::Changes) => {
            Subject::Change(changes().changes.remove(0).id)
        }
        _ => return None,
    })
}

/// What somebody finds who may do less: every part of the pages that open for
/// them, with something explained, a page that does not open, and the forms
/// that they may fill in.
fn visit(
    who: &str,
    access: Access,
    kit: Kit,
    mut show: impl FnMut(&str, &Window, &Kit, Size),
) {
    let mut desk = window(access.clone());
    go(&mut desk, Do::Tick(Clock::new(NOW, 60)));
    let all = || MENU.iter().flat_map(|group| group.pages).copied();
    let open = all().filter(|page| access.opens(*page));
    let closed = all().find(|page| !access.opens(*page));
    for page in open.chain(closed) {
        let tabs = access.tabs(page).skip(1).map(Do::Tab);
        let steps = std::iter::once(Do::Open(page)).chain(tabs);
        for (part, step) in steps.enumerate() {
            go(&mut desk, step);
            if let Some(subject) = something(page, desk.tab) {
                go(&mut desk, Do::Look(subject));
            }
            let name = format!("{who}-{}-{part}", page.name());
            show(&name, &desk, &kit, Size::new(1440.0, 900.0));
        }
    }
    let clara = people().accounts.remove(2).id;
    for (form, account) in [("change", Some(clara)), ("new", None)] {
        go(&mut desk, Do::Open(Page::People));
        let write = Do::WriteAccount(account);
        if !desk.may(&write) {
            continue;
        }
        go(&mut desk, write);
        go(&mut desk, Do::AllRights(true));
        let tall = Size::new(1440.0, 1800.0);
        show(&format!("{who}-{form}"), &desk, &kit, tall);
    }
}

/// What two people find who may do less.
fn visits(kit: Kit, mut show: impl FnMut(&str, &Window, &Kit, Size)) {
    visit("only-reads", only_reads(), kit, &mut show);
    visit("only-people", only_people(), kit, &mut show);
}

/// All of it.
fn everywhere(text: f32, mut show: impl FnMut(&str, &Window, &Kit, Size)) {
    tour(Kit::new(text), &mut show);
    visits(Kit::new(text), &mut show);
}

#[test]
fn every_page_can_be_drawn() {
    let mut stage = Stage::new(1440.0, 900.0);
    let folder = std::env::var_os("FERREX_CONSOLE_PICTURES");
    for (text, also) in [(USUAL, ""), (LARGE, "-large-text")] {
        everywhere(text, |name, desk, kit, size| {
            stage.reset(size);
            // The first frames ask for images and fonts, and later ones have
            // them.
            let before = if folder.is_some() { 6 } else { 0 };
            for _ in 0..before {
                stage.draw(desk.view(kit));
            }
            let pixels = stage.draw(desk.view(kit));
            let first = &pixels[..4];
            let drawn = pixels.chunks(4).any(|pixel| pixel != first);
            assert!(drawn, "{name}{also} is empty");
            let Some(folder) = &folder else { return };
            let file = PathBuf::from(folder).join(format!("{name}{also}.png"));
            let (width, height) = (size.width as u32, size.height as u32);
            image::RgbaImage::from_raw(width, height, pixels)
                .unwrap()
                .save(file)
                .unwrap();
        });
    }
}

/// Uses all of the console without a pointer.
fn with_the_keyboard_alone(text: f32) {
    let mut stage = Stage::new(1440.0, 900.0);
    let mut drawn = HashSet::new();
    let mut wrong = Vec::new();
    everywhere(text, |name, desk, kit, size| {
        stage.reset(size);
        let said = stage.with(desk.view(kit), |page, renderer, _| {
            let mut walk = Walk::new(page, renderer, size);
            walk.through(&mut drawn);
            let mut revealed = walk.revealed.iter();
            let reveals =
                |one: &Message| matches!(one, Message::Desk(Do::Reveal(_)));
            if !revealed.all(reveals) {
                walk.wrong.push(format!("Ctrl+H says {:?}", walk.revealed));
            }
            // Escape shuts what lies over the page, but drops no form there.
            let covered = walk.says("Details") || desk.question.is_some();
            let escape = Key::Named(Named::Escape);
            let (_, said) = walk.press(escape, Modifiers::empty());
            let closes = said
                .iter()
                .any(|one| matches!(one, Message::Desk(Do::Shut | Do::No)));
            if closes != covered {
                walk.wrong.push(format!("Escape says {said:?}"));
            }
            walk.wrong
        });
        wrong.extend(said.into_iter().map(|one| format!("{name}: {one}")));
    });
    assert!(wrong.is_empty(), "{wrong:#?}");
}

#[test]
fn every_page_can_be_used_with_the_keyboard_alone() {
    with_the_keyboard_alone(USUAL);
}

#[test]
fn every_page_can_be_used_with_the_keyboard_alone_and_large_text() {
    with_the_keyboard_alone(LARGE);
}

#[test]
fn the_keyboard_reaches_whatever_the_pointer_can_press() {
    let mut stage = Stage::new(1440.0, 900.0);
    let mut reach = |page: &str, desk: &Window, kit: &Kit, size: Size| {
        stage.reset(size);
        // A switch also takes a press a little around itself, and each control
        // rounds on its own.
        let around = kit.px(6.0) + 1.0;
        let (missed, pressed) = stage
            .with(desk.view(kit), |page, renderer, _| {
                Keyboard::misses(page, renderer, size, around)
            });
        assert!(
            missed.is_empty(),
            "{page}: only a pointer gets to {missed:?}"
        );
        // A page that does not open has little more than the menu, and a
        // question lets nobody get to more than its answers.
        let all = desk.console.access.is_administrator();
        let asks = desk.question.is_some();
        let enough = if all && !asks { 100 } else { 20 };
        assert!(pressed > enough, "{page}: {pressed}");
    };
    everywhere(USUAL, &mut reach);
    everywhere(LARGE, &mut reach);
}

#[test]
fn whatever_can_be_pressed_is_allowed() {
    let mut stage = Stage::new(1440.0, 900.0);
    let renderer = &mut stage.renderer;
    let mut offered = 0;
    visits(Kit::new(USUAL), |page, desk, kit, _| {
        // All of a page fits into this.
        let size = Size::new(1440.0, 2400.0);
        let mut view = UserInterface::build(
            desk.view(kit),
            size,
            Cache::default(),
            renderer,
        );
        let mut keyboard = Keyboard::default();
        view.operate(renderer, &mut keyboard);
        let mut said = Vec::new();
        for control in &keyboard.0 {
            // Some have several choices beside each other.
            for share in [0.2, 0.5, 0.8] {
                let x = control.x + share * control.width;
                let position = Point::new(x, control.center_y());
                let button = mouse::Button::Left;
                let press = [
                    mouse::Event::CursorMoved { position },
                    mouse::Event::ButtonPressed(button),
                    mouse::Event::ButtonReleased(button),
                ];
                // The second press closes a list that the first one opened.
                for _ in 0..2 {
                    view.update(
                        &press.map(Event::Mouse),
                        mouse::Cursor::Available(position),
                        renderer,
                        &mut clipboard::Null,
                        &mut said,
                    );
                }
            }
        }
        for message in said {
            let Message::Desk(message) = message else {
                continue;
            };
            assert!(desk.may(&message), "{page}: {message:?}");
            offered += 1;
        }
    });
    assert!(offered > 100, "{offered}");
}

#[test]
fn whoever_only_looks_finds_no_button_that_changes_something() {
    let mut stage = Stage::new(1440.0, 1800.0);
    let kit = Kit::new(USUAL);
    visit("only-reads", only_reads(), kit, |name, desk, kit, _| {
        let mut has = |words: &str| stage.find(desk.view(kit), words).is_some();
        let missing: &[&str] = match (desk.page(), desk.tab) {
            // The disks belong to the libraries.
            (Page::Overview, _) => &["Storage"],
            (Page::Activity, _) => &["Stop"],
            (Page::Jobs, _) => &["Run now", "Try again", "Forget"],
            (Page::Playback, _) => &["Test hardware"],
            (Page::Backups, _) => {
                &["Bring one in", "Back up now", "Restore", "Delete"]
            }
            (Page::People, Tab::Accounts) => {
                &["Add a person", "Sign out", "Change", "Delete"]
            }
            (Page::Network, _) => {
                // The phone apps name both the page and this setting.
                assert!(has("Web address") && has("Read only"));
                &[]
            }
            _ => &[],
        };
        for words in missing {
            assert!(!has(words), "{name}: {words}");
        }
    });
}

fn typed(blank: Blank, text: &str) -> Do {
    Do::EditConnection(Fill::Text(blank, text.into()))
}

fn asked(effects: &[Effect]) -> Vec<String> {
    let asked = effects.iter().filter_map(|effect| match effect {
        Effect::Desk(desk::Effect::Ask(request)) => {
            Some(format!("{} {}", request.method.name(), request.path))
        }
        _ => None,
    });
    asked.collect()
}

/// Presses the word `name` where it is drawn, and passes on what it causes.
fn press(stage: &mut Stage, desk: &mut Window, name: &str) -> Vec<Effect> {
    let kit = Kit::new(1.0);
    let place = stage.find(desk.view(&kit), name);
    let place = place.unwrap_or_else(|| panic!("there is no {name:?}"));
    let middle = place.center();
    let mut messages = stage.point(desk.view(&kit), middle.x, middle.y);
    messages.extend(stage.press(desk.view(&kit)));
    messages.extend(stage.release(desk.view(&kit)));
    messages
        .into_iter()
        .flat_map(|one| desk.update(one))
        .collect()
}

#[test]
fn broadcast_source_setup_opens_from_a_search() {
    use ferrex_console::broadcast::SETUP;

    let mut stage = Stage::new(1440., 900.);
    let mut desk = desk();
    act(&mut desk, Do::Search("DVR".into()));
    let effects = press(&mut stage, &mut desk, "Live TV");
    assert_eq!((desk.page(), desk.tab), (Page::Libraries, Tab::Broadcast));
    assert!(desk.search.is_empty());
    assert!(asked(&effects).contains(&format!("GET {SETUP}")));
}

#[test]
fn broadcast_source_setup_reviews_access_and_masks_private_addresses() {
    use ferrex_console::broadcast::{
        Action, Field, Form, Kind, Line, Person, SETUP, Setup,
    };
    let mut stage = Stage::new(1440., 900.);
    let mut desk = desk();
    act(&mut desk, Do::Open(Page::Libraries));
    let query = act(&mut desk, Do::Tab(Tab::Broadcast))
        .into_iter()
        .find_map(|effect| match effect {
            desk::Effect::Ask(r) if r.path == SETUP => Some(r.ask),
            _ => None,
        })
        .unwrap();
    let mut storage = Form::new(Kind::Storage, None);
    storage.values.extend([
        (Field::Directory, "/recordings".into()),
        (Field::Quota, "100".into()),
        (Field::Minutes, "60".into()),
        (Field::Trash, "48".into()),
    ]);
    let viewer = Uuid::from_u128(20);
    let setup = Setup {
        revision: "first".into(),
        configured: true,
        restart: false,
        storage,
        report: "7.5 GiB recorded · 92.5 GiB available".into(),
        people: vec![
            Person {
                id: viewer,
                name: "Anna".into(),
            },
            Person {
                id: Uuid::from_u128(21),
                name: "Ben".into(),
            },
        ],
        accounts: vec![],
        libraries: vec![],
        sources: vec![],
    };
    act(&mut desk, Do::Answered(query, ok(&setup)));

    let inspect = |stage: &mut Stage,
                   desk: &Window,
                   name: &str,
                   width: u32,
                   height: u32,
                   scale: f32| {
        let size = Size::new(width as f32, height as f32);
        let kit = Kit::new(scale);
        stage.reset(size);
        if let Some(folder) = std::env::var_os("FERREX_CONSOLE_PICTURES") {
            for _ in 0..3 {
                stage.draw(desk.view(&kit));
            }
            image::RgbaImage::from_raw(
                width,
                height,
                stage.draw(desk.view(&kit)),
            )
            .unwrap()
            .save(PathBuf::from(folder).join(format!("{name}.png")))
            .unwrap();
        }
        stage.with(desk.view(&kit), |page, renderer, _| {
            let mut walk = Walk::new(page, renderer, size);
            let done = walk.through(&mut HashSet::new());
            assert!(
                done.is_some() && walk.wrong.is_empty(),
                "{name} · {:#?}",
                walk.wrong
            );
        });
        stage.reset(Size::new(1440., 900.));
    };
    inspect(&mut stage, &desk, "native-tv", 1440, 900, USUAL);
    assert!(asked(&press(&mut stage, &mut desk, "M3U or M3U8")).is_empty());
    assert_eq!(desk.broadcast.form.as_ref().unwrap().kind, Kind::Playlist);
    let input =
        |field, text: &str| Do::Broadcast(Action::Input(field, text.into()));
    act(&mut desk, input(Field::Name, "Household TV"));
    act(
        &mut desk,
        input(Field::Location, "https://tv.invalid/private/list.m3u"),
    );
    act(&mut desk, Do::Reveal("live-Location".into()));
    assert!(desk.revealed.is_some());
    let draft = desk.broadcast.form.clone();
    act(&mut desk, Do::Search("M3U".into()));
    assert!(desk.revealed.is_none());
    let effects = press(&mut stage, &mut desk, "Live TV");
    assert!(!asked(&effects).contains(&format!("GET {SETUP}")));
    assert!(desk.question.is_none() && desk.search.is_empty());
    assert!(desk.broadcast.form == draft && desk.revealed.is_none());
    act(&mut desk, Do::Reveal("live-Location".into()));
    assert!(desk.revealed.is_some());
    assert!(
        asked(&press(&mut stage, &mut desk, "Stream and guide options"))
            .is_empty()
    );
    assert!(desk.revealed.is_none());
    act(&mut desk, input(Field::Streams, "0"));
    assert!(desk.broadcast.form.as_ref().unwrap().problem().is_some());
    act(&mut desk, input(Field::Streams, "2"));
    act(&mut desk, Do::Broadcast(Action::View(viewer)));
    inspect(&mut stage, &desk, "native-tv-options", 1000, 700, LARGE);
    act(&mut desk, Do::Broadcast(Action::Options));
    inspect(&mut stage, &desk, "native-tv-source", 1440, 900, USUAL);
    assert!(act(&mut desk, Do::Broadcast(Action::Review(false))).is_empty());
    let summary = desk
        .broadcast
        .lines()
        .into_iter()
        .find_map(|line| match line {
            Line::Note(note) if note.contains("Household TV") => Some(note),
            _ => None,
        })
        .unwrap();
    assert!(summary.contains("Anna") && !summary.contains("Ben"));
    assert!(!summary.contains("tv.invalid"));
    let preview = desk.broadcast.lines();
    assert!(!format!("{preview:?}").contains("tv.invalid"));
    assert!(preview.iter().any(|line|matches!(line,Line::Summary(values) if values.contains(&("Stream limit","2".into())))));
    inspect(&mut stage, &desk, "native-tv-review", 1440, 900, USUAL);
    inspect(
        &mut stage,
        &desk,
        "native-tv-review-large",
        1000,
        700,
        LARGE,
    );
    assert_eq!(
        asked(&press(&mut stage, &mut desk, "Save settings")),
        [format!("PUT {SETUP}")]
    );
}

#[test]
fn the_issue_count_opens_the_list_but_only_a_failed_action_interrupts() {
    let mut stage = Stage::new(1440.0, 900.0);
    let mut desk = desk();
    let kit = Kit::new(1.0);
    let search = iced::widget::Id::from("console:search");
    let before = stage.find(desk.view(&kit), search.clone()).unwrap();
    assert!(desk.alarms() > 0 && desk.console.alert().is_none());
    assert!(stage.find(desk.view(&kit), "Server issues").is_none());
    let icon = iced::widget::Id::from("console:issues");
    let point = stage.find(desk.view(&kit), icon).unwrap().center();
    stage.point(desk.view(&kit), point.x, point.y);
    let mut messages = stage.press(desk.view(&kit));
    messages.extend(stage.release(desk.view(&kit)));
    for message in messages {
        desk.update(message);
    }
    assert!(desk.reviewing_issues);
    assert!(stage.find(desk.view(&kit), "Server issues").is_some());
    press(&mut stage, &mut desk, "Close");
    assert!(!desk.reviewing_issues);
    act(&mut desk, Do::NoBrowser("Help"));
    assert!(stage.find(desk.view(&kit), "Action failed").is_some());
    let effects = press(&mut stage, &mut desk, "Dismiss");
    assert!(asked(&effects).is_empty());
    assert!(desk.console.alert().is_none());
    assert_eq!(stage.find(desk.view(&kit), search), Some(before));
}

#[test]
fn stopping_a_film_asks_first() {
    let mut stage = Stage::new(1440.0, 900.0);
    let mut desk = desk();
    press(&mut stage, &mut desk, "Activity");
    assert_eq!(desk.page(), Page::Activity);
    press(&mut stage, &mut desk, "Spirited Away");
    let effects = press(&mut stage, &mut desk, "Stop");
    assert_eq!(asked(&effects), Vec::<String>::new(), "not yet");
    let effects = press(&mut stage, &mut desk, "Cancel");
    assert_eq!(asked(&effects), Vec::<String>::new(), "they thought again");
    press(&mut stage, &mut desk, "Stop");
    // Pressing Enter once more than somebody meant to is not a yes.
    let kit = Kit::new(USUAL);
    stage.wait(desk.view(&kit), 16);
    let said = stage.key(desk.view(&kit), Named::Enter, Modifiers::empty());
    assert!(matches!(said[..], [Message::Desk(Do::No)]), "{said:?}");
    let effects = desk.update(Message::Desk(Do::Yes));
    assert_eq!(asked(&effects), ["POST /api/v1/admin/playback/stop"]);
}

#[test]
fn a_library_is_added_and_its_scan_is_stopped() {
    let mut stage = Stage::new(1440.0, 900.0);
    let mut desk = desk();
    act(&mut desk, Do::Open(Page::Libraries));
    press(&mut stage, &mut desk, "Films");
    let effects = press(&mut stage, &mut desk, "Stop");
    let films = libraries().all[1].id;
    let scan = format!("POST /api/v1/admin/libraries/{films}/scan");
    assert_eq!(asked(&effects), [scan]);

    let effects = press(&mut stage, &mut desk, "Add a library");
    assert_eq!(asked(&effects), ["GET /api/v1/admin/folders"]);
    let begin = Ask::Folders(String::new());
    act(&mut desk, Do::Answered(begin, ok(&place())));
    let effects = press(&mut stage, &mut desk, "Concerts");
    let inside = "GET /api/v1/admin/folders?in=%2Fmnt%2Fmedia%2FConcerts";
    assert_eq!(asked(&effects), [inside]);
    press(&mut stage, &mut desk, "Take this folder");
    let effects = press(&mut stage, &mut desk, "Save");
    assert_eq!(asked(&effects), ["POST /api/v1/admin/libraries"]);
}

#[test]
fn a_file_gets_another_title() {
    let mut stage = Stage::new(1440.0, 900.0);
    let mut desk = desk();
    let effects = act(&mut desk, Do::Open(Page::Review));
    settle(&mut desk, effects);
    press(&mut stage, &mut desk, "2019, short film");
    let effects = press(&mut stage, &mut desk, "Use The Fall (2019)");
    assert_eq!(asked(&effects), ["POST /api/v1/admin/review/decide"]);
}

#[test]
fn playback_markers_show_scan_progress_and_keep_pause_on_the_overview() {
    use ferrex_console::review::markers::MarkerMaintenance;
    let mut stage = Stage::new(1440.0, 1000.0);
    let mut desk = desk();
    let kit = Kit::new(USUAL);
    go(&mut desk, Do::Open(Page::PlaybackMarkers));
    let status = desk.console.review.markers.scan_status().unwrap();
    assert_eq!(status.progress, Some((314, 318)));
    let title = stage.find(desk.view(&kit), status.title.as_str()).unwrap();
    let coverage = stage.find(desk.view(&kit), "Library coverage").unwrap();
    assert!(title.y < coverage.y);
    assert!(asked(&press(&mut stage, &mut desk, "Retry failed")).is_empty());
    assert!(desk.console.review.markers.confirmation().is_some());
    assert!(asked(&press(&mut stage, &mut desk, "Go back")).is_empty());

    let filtered = press(&mut stage, &mut desk, "Show failed");
    assert!(asked(&filtered).iter().any(|s| s.contains("failed=true")));
    follow(&mut desk, filtered);
    assert!(desk.console.review.markers.failed_only());
    assert!(stage.find(desk.view(&kit), "The Last Reel").is_none());
    let failed = press(&mut stage, &mut desk, "Summer Crossing.mkv");
    assert!(asked(&failed).is_empty());
    let status = desk.console.review.markers.scan_status().unwrap();
    assert!(status.warning);
    assert!(
        stage
            .find(desk.view(&kit), status.issue.unwrap().as_str())
            .is_some()
    );
    let all = press(&mut stage, &mut desk, "Show all files");
    follow(&mut desk, all);
    assert!(!desk.console.review.markers.failed_only());

    let open = press(&mut stage, &mut desk, "Midnight Expressway.mkv");
    assert!(asked(&open).is_empty());
    assert!(desk.console.review.markers.selected.is_some());
    let status = desk.console.review.markers.scan_status().unwrap();
    let stage_name =
        stage.find(desk.view(&kit), status.title.as_str()).unwrap();
    let controls = stage.find(desk.view(&kit), "Analyze file").unwrap();
    assert!(stage_name.y < controls.y);
    for name in ["Pause scans", "Retry failed"] {
        assert!(stage.find(desk.view(&kit), name).is_none(), "{name}");
    }
    let back = press(&mut stage, &mut desk, "Library overview");
    follow(&mut desk, back);
    assert!(desk.console.review.markers.selected.is_none());
    let effects = press(&mut stage, &mut desk, "Pause scans");
    let pause = effects.iter().find_map(|effect| match effect {
        Effect::Desk(desk::Effect::Ask(request)) => request.body.as_deref(),
        _ => None,
    });
    assert_eq!(
        serde_json::from_str::<MarkerMaintenance>(pause.unwrap()).unwrap(),
        MarkerMaintenance::Pause { paused: true }
    );
}

#[test]
fn playback_markers_ask_before_analyzing_a_whole_season() {
    use ferrex_console::{review::markers::Action, sample::marker_series};
    let series = marker_series();
    let mut stage = Stage::new(1440.0, 900.0);
    let mut desk = desk();
    go(&mut desk, Do::Open(Page::PlaybackMarkers));
    go(&mut desk, Do::MarkerReview(Action::Open(series.library_id)));
    for button in [
        series.files[0].name.as_str(),
        "Cancel season scans",
        "Go back",
        "Analyze season",
    ] {
        assert!(asked(&press(&mut stage, &mut desk, button)).is_empty());
    }
    let effects = press(&mut stage, &mut desk, "Start season analysis");
    assert_eq!(
        asked(&effects),
        [format!(
            "POST /api/v1/admin/playback-markers/libraries/{}",
            series.library_id
        )]
    );
    settle(
        &mut desk,
        effects
            .into_iter()
            .filter_map(|e| match e {
                Effect::Desk(effect) => Some(effect),
                Effect::KeepPanes(_) => None,
            })
            .collect(),
    );
    assert!(
        desk.console
            .review
            .markers
            .selected
            .as_ref()
            .unwrap()
            .queued
    );
    assert_eq!(
        desk.console.review.markers.page.as_ref().unwrap().queued,
        12
    );
}

#[test]
fn playback_markers_and_related_releases_are_separate_actions() {
    use ferrex_console::{review::Group, sample::review};
    let mut stage = Stage::new(900.0, 640.0);
    let mut desk = desk();
    go(&mut desk, Do::Open(Page::Review));
    let ask = act(&mut desk, Do::ReviewGroup(Group::Unmatched))
        .into_iter()
        .find_map(|effect| match effect {
            desk::Effect::Ask(request) => Some(request.ask),
            _ => None,
        })
        .unwrap();
    let mut releases = review();
    releases.items.truncate(2);
    for item in &mut releases.items {
        item.library = Uuid::from_u128(30);
        item.local_episode_of = Some(Uuid::from_u128(31));
        item.local_version = Some(4);
    }
    act(&mut desk, Do::Answered(ask, ok(&releases)));
    let name = desk.console.review.related_label().unwrap();
    assert!(asked(&press(&mut stage, &mut desk, &name)).is_empty());
    assert_eq!(desk.console.review.picked().count(), 2);
    assert!(desk.console.review.markers.library().is_none());
    let effects = press(&mut stage, &mut desk, "Playback markers");
    let library = ferrex_console::sample::marker_library().library_id;
    assert_eq!(desk.page(), Page::PlaybackMarkers);
    let calls = asked(&effects);
    let route =
        format!("GET /api/v1/admin/playback-markers/libraries/{library}");
    assert_eq!(calls.iter().filter(|p| p.as_str() == route).count(), 1);
    assert!(calls.iter().all(|p| !p.contains("/admin/review")));
    assert_eq!(desk.console.review.picked().count(), 0);
    assert_eq!(desk.console.review.markers.library(), Some(library));
}

#[test]
fn playback_markers_open_a_file_and_preview_a_split_credit_roll() {
    use ferrex_console::sample::{marker_file, marker_library};
    let mut stage = Stage::new(1440.0, 1800.0);
    let mut desk = desk();
    let mut click = |name: &str, desk: &mut Window| {
        let requests = press(&mut stage, desk, name);
        let sent = asked(&requests);
        let effects = requests
            .into_iter()
            .filter_map(|e| match e {
                Effect::Desk(effect) => Some(effect),
                Effect::KeepPanes(_) => None,
            })
            .collect();
        settle(desk, effects);
        sent
    };
    let library = marker_library().library_id;
    let calls = click("Playback markers", &mut desk);
    assert_eq!(desk.page(), Page::PlaybackMarkers);
    assert!(calls.contains(&format!(
        "GET /api/v1/admin/playback-markers/libraries/{library}"
    )));
    assert!(calls.iter().all(|p| !p.contains("/admin/review")));
    let reported = ferrex_console::sample::reported_marker_file().file_id;
    let route = format!("/api/v1/admin/playback-markers/files/{reported}");
    assert_eq!(click("After the Rain", &mut desk), [format!("GET {route}")]);
    assert_eq!(
        click("Check landing", &mut desk),
        [format!("POST {route}/edge")]
    );
    assert!(
        desk.console
            .review
            .markers
            .edge()
            .is_some_and(|edge| !edge.editable())
    );
    assert!(click("Back to reports", &mut desk).is_empty());
    assert!(click("Dismiss reports", &mut desk).is_empty());
    assert_eq!(
        click("Keep timings and dismiss", &mut desk),
        [format!("POST {route}")]
    );
    assert_eq!(
        desk.console.review.markers.page.as_ref().unwrap().reported,
        0
    );

    let file = marker_file().file_id;
    let route = format!("/api/v1/admin/playback-markers/files/{file}");
    assert_eq!(click("The Last Reel", &mut desk), [format!("GET {route}")]);
    assert_eq!(
        click("Check start", &mut desk),
        [format!("POST {route}/edge")]
    );
    assert!(desk.console.review.markers.edge().is_some());
    assert!(click("1:49:59.96", &mut desk).is_empty());
    assert_eq!(
        desk.console.review.markers.draft.rows[0].start,
        "1:49:59.96"
    );
    assert!(desk.console.review.markers.edge().is_none());
    assert!(click("Add to draft", &mut desk).is_empty());
    assert_eq!(desk.console.review.markers.draft.rows.len(), 3);
    assert_eq!(click("Preview", &mut desk), [format!("POST {route}")]);
    assert!(desk.console.review.markers.preview().is_some());
}

#[test]
fn a_right_is_denied_to_one_person() {
    let mut stage = Stage::new(1440.0, 1800.0);
    let mut desk = desk();
    act(&mut desk, Do::Open(Page::People));
    press(&mut stage, &mut desk, "Ben");
    press(&mut stage, &mut desk, "Change");
    press(&mut stage, &mut desk, "All rights");
    // The first one is about playing films.
    press(&mut stage, &mut desk, "Deny");
    let ben = people().accounts[1].id;
    let effects = press(&mut stage, &mut desk, "Save");
    assert_eq!(asked(&effects), [format!("PUT /api/v1/admin/people/{ben}")]);
    let bodies = effects.iter().filter_map(|effect| match effect {
        Effect::Desk(desk::Effect::Ask(request)) => request.body.as_deref(),
        _ => None,
    });
    let denied = r#""exceptions":[{"right":"media:stream","allowed":false}]"#;
    assert!(bodies.collect::<String>().contains(denied));
}

#[test]
fn a_place_for_messages_is_tried_and_added() {
    let mut stage = Stage::new(1440.0, 1100.0);
    let mut desk = desk();
    press(&mut stage, &mut desk, "Connections");
    assert_eq!(desk.page(), Page::Connections);
    press(&mut stage, &mut desk, "Messages");
    press(&mut stage, &mut desk, "Add a place");
    let kit = Kit::new(1.0);
    let password = "Password or token";
    assert!(stage.find(desk.view(&kit), password).is_some(), "for ntfy");
    press(&mut stage, &mut desk, "Discord");
    assert!(stage.find(desk.view(&kit), password).is_none(), "not here");
    let effects = press(&mut stage, &mut desk, "Send a test");
    assert_eq!(asked(&effects), Vec::<String>::new(), "it has no address");
    assert!(
        stage
            .find(desk.view(&kit), "Something is missing. Enter the address.")
            .is_some()
    );
    let address = "https://discord.com/api/webhooks/2237/secret";
    act(&mut desk, typed(Blank::Address, address));
    let effects = press(&mut stage, &mut desk, "Send a test");
    let sent = "POST /api/v1/admin/connections/notify/try";
    assert_eq!(asked(&effects), [sent]);
    let effects = press(&mut stage, &mut desk, "Save");
    assert_eq!(asked(&effects), ["POST /api/v1/admin/connections/notify"]);
}

/// Connects the program of the open form, which cannot reach this server.
/// Returns what the desk does about it.
fn is_cut_off(desk: &mut Window) -> Vec<desk::Effect> {
    let effects = act(desk, Do::SaveConnection);
    let [desk::Effect::Ask(connect)] = effects.as_slice() else {
        panic!("{effects:?}")
    };
    let refused = Ok((422, cut_off()));
    act(desk, Do::Answered(connect.ask.clone(), refused))
}

#[test]
fn whoever_is_told_what_to_enter_reads_all_of_it_and_finds_the_field() {
    let mut desk = desk();
    act(&mut desk, Do::Open(Page::Connections));
    act(&mut desk, Do::Connect(Part::Program));
    act(&mut desk, typed(Blank::Address, "http://nas:8080"));
    act(&mut desk, typed(Blank::Key, "0123456789abcdef"));
    go(&mut desk, Do::TryDraft);
    let field = Blank::Reach.id();
    let effects = is_cut_off(&mut desk);
    assert_eq!(effects, [desk::Effect::Reveal(field)]);
    let (title, why) = desk.connection.as_ref().unwrap().wrong.clone().unwrap();
    let why = format!("{title}. {why}.");
    for (size, text) in [
        (Size::new(1440.0, 900.0), USUAL),
        (Size::new(900.0, 640.0), USUAL),
        (Size::new(1440.0, 900.0), LARGE),
        (Size::new(900.0, 640.0), LARGE),
    ] {
        let kit = Kit::new(text);
        let mut stage = Stage::new(size.width, size.height);
        // Where there is no room for all of it, it scrolls, and the field for
        // it can still be seen.
        let fits = text == USUAL || size.width > 1000.0;
        for part in why.splitn(2, '\n').filter(|_| fits) {
            let seen = stage.find(desk.view(&kit), part).unwrap();
            let whole = prose_height(&kit, part, Type::Small, seen.width);
            let hidden = whole - seen.height;
            assert!(hidden < 1.0, "{hidden} hidden at {size:?}: {part}");
        }
        stage.operate(desk.view(&kit), focus::show::<()>(field));
        let there = stage.find(desk.view(&kit), Id::new(field)).unwrap();
        assert!(there.height >= kit.px(30.0), "{there:?} at {size:?}");
    }
}

#[test]
fn a_program_that_ferrex_cannot_set_up_gets_an_address() {
    let mut stage = Stage::new(1440.0, 900.0);
    let mut desk = desk();
    press(&mut stage, &mut desk, "Connections");
    press(&mut stage, &mut desk, "Connect one");
    let kit = Kit::new(1.0);
    let shows = |stage: &mut Stage, desk: &Window, words: &str| {
        stage.find(desk.view(&kit), words).is_some()
    };
    assert!(shows(&mut stage, &desk, "It is set up"));
    assert!(shows(&mut stage, &desk, "API key"));
    let effects = press(&mut stage, &mut desk, "By hand");
    let programs = "POST /api/v1/admin/connections/programs";
    assert_eq!(asked(&effects), [format!("{programs}/look")]);
    assert!(!shows(&mut stage, &desk, "API key"), "nobody needs it");
    act(&mut desk, typed(Blank::Name, "TV recorder"));
    let effects = press(&mut stage, &mut desk, "Make the address");
    assert_eq!(asked(&effects), [programs]);
    let effects = effects.into_iter().filter_map(|effect| match effect {
        Effect::Desk(effect) => Some(effect),
        Effect::KeepPanes(_) => None,
    });
    settle(&mut desk, effects.collect());
    let script = "For a script, with your own path";
    assert!(shows(&mut stage, &desk, script));
    press(&mut stage, &mut desk, "Done");
    assert_eq!(desk.connection, None);
}

#[test]
fn a_folder_without_a_library_gets_one() {
    let mut stage = Stage::new(1440.0, 900.0);
    let mut desk = desk();
    act(&mut desk, Do::Open(Page::Connections));
    press(&mut stage, &mut desk, "Series finder");
    press(&mut stage, &mut desk, "Add a library");
    assert_eq!(desk.page(), Page::Libraries);
    let draft = desk.library.as_ref().unwrap();
    assert_eq!(draft.folders, ["/mnt/media/anime"]);
}

/// Lets the server answer what a press has caused.
fn follow(desk: &mut Window, effects: Vec<Effect>) {
    let effects = effects.into_iter().filter_map(|effect| match effect {
        Effect::Desk(effect) => Some(effect),
        Effect::KeepPanes(_) => None,
    });
    settle(desk, effects.collect());
}

#[test]
fn titles_are_taken_and_rules_count_once_somebody_has_seen_what_they_do() {
    let mut stage = Stage::new(1440.0, 1100.0);
    let mut desk = desk();
    let mut press = |desk: &mut Window, name: &str| {
        let effects = press(&mut stage, desk, name);
        let asks = asked(&effects);
        follow(desk, effects);
        asks
    };
    press(&mut desk, "Sources");
    assert_eq!(desk.page(), Page::Sources);
    let id = origins()[0].id;
    let north = format!("/api/v1/admin/origins/{id}");
    press(&mut desk, "North TV");
    let look = press(&mut desk, "Look again");
    assert_eq!(look, [format!("POST {north}/refresh")]);

    press(&mut desk, "Catalogue");
    press(&mut desk, "Annihilation");
    let titles = offers(id);
    let title = titles.iter().find(|one| one.title == "Annihilation");
    let title = title.unwrap().id;
    let out = press(&mut desk, "Leave it out");
    assert_eq!(out, [format!("PUT {north}/offers/{title}")]);

    // Somebody changes a rule, and sees what that does before it counts.
    press(&mut desk, "Rules");
    press(&mut desk, "New releases and 4K films");
    let asks = press(&mut desk, "1080p");
    let preview = format!("POST {north}/rules/preview");
    assert!(asks.contains(&preview), "{asks:?}");
    assert_eq!(press(&mut desk, "Apply"), [format!("PUT {north}/rules")]);
}

/// What nobody can name is compared with what it could be.
#[test]
fn a_title_of_a_source_gets_its_film_in_review() {
    let mut stage = Stage::new(1440.0, 900.0);
    let mut desk = desk();
    go(&mut desk, Do::Open(Page::Review));
    let effects = press(&mut stage, &mut desk, "From sources");
    follow(&mut desk, effects);
    let kit = Kit::new(USUAL);
    for words in ["At North TV", "EN | The Fall 4K", "Would add 4K"] {
        assert!(stage.find(desk.view(&kit), words).is_some(), "{words}");
    }
    let path = "Copy the path";
    assert!(stage.find(desk.view(&kit), path).is_none(), "it is no file");
    let effects = press(&mut stage, &mut desk, "Use The Fall (2006)");
    let (north, fall) = (origins()[0].id, unclear()[0].id);
    let decides = format!("PUT /api/v1/admin/origins/{north}/offers/{fall}");
    assert_eq!(asked(&effects), [decides]);
}

#[test]
fn only_some_people_watch_from_a_source() {
    let mut stage = Stage::new(1440.0, 900.0);
    let mut desk = desk();
    let id = origins()[0].id;
    go(&mut desk, Do::OpenSource(id, Tab::Viewers));
    let guest = people().accounts[3].clone();
    let effects = press(&mut stage, &mut desk, &guest.name);
    let audience = format!("PUT /api/v1/admin/origins/{id}/audience");
    assert_eq!(asked(&effects), [audience]);
    let may = Do::LetWatch(id, Who::Account(guest.id, true));
    assert!(desk.may(&may));
}

/// Until its owner has agreed, there is one thing to do about a friend's
/// server, and nothing in it to choose from.
#[test]
fn a_friend_who_has_not_agreed_yet_can_only_be_asked() {
    let mut stage = Stage::new(1440.0, 900.0);
    let mut desk = desk();
    let there = |stage: &mut Stage, desk: &Window, name: &str| {
        stage.find(desk.view(&Kit::new(1.0)), name).is_some()
    };
    let [north, _, _, berg] = [0, 1, 2, 3].map(|at| origins()[at].clone());
    let parts = ["Catalogue", "Rules", "Who may watch"];
    let effects = press(&mut stage, &mut desk, "Sources");
    follow(&mut desk, effects);
    let effects = press(&mut stage, &mut desk, &north.name);
    follow(&mut desk, effects);
    for part in parts {
        assert!(there(&mut stage, &desk, part), "{part}");
    }
    let effects = press(&mut stage, &mut desk, &berg.name);
    follow(&mut desk, effects);
    for part in parts.into_iter().chain(["Disconnect", "Change"]) {
        assert!(!there(&mut stage, &desk, part), "{part}");
    }
    assert!(there(&mut stage, &desk, "What happens next"));
    assert!(there(&mut stage, &desk, "Give it up"));
    let effects = press(&mut stage, &mut desk, "Ask again now");
    let berg = format!("POST /api/v1/admin/origins/{}/refresh", berg.id);
    assert_eq!(asked(&effects), [berg]);
}

#[test]
fn a_friend_is_let_in_and_another_one_invited() {
    let mut stage = Stage::new(1440.0, 1100.0);
    let mut desk = desk();
    let mut press = |desk: &mut Window, name: &str| {
        let effects = press(&mut stage, desk, name);
        let asks = asked(&effects);
        let copied = effects.iter().find_map(|one| match one {
            Effect::Desk(desk::Effect::Copy(text)) => Some(text.clone()),
            _ => None,
        });
        follow(desk, effects);
        (asks, copied)
    };
    press(&mut desk, "Sources");
    press(&mut desk, "Theo");
    let theo = format!("/api/v1/admin/shares/{}", shares()[1].id);
    let (asks, _) = press(&mut desk, "They are the same, let Theo in");
    assert_eq!(asks, [format!("POST {theo}/agree")]);

    press(&mut desk, "Share");
    let name = share::Edit::Text(share::Blank::Name, "Dana".into());
    go(&mut desk, Do::EditShare(name));
    press(&mut desk, "Films");
    let (asks, _) = press(&mut desk, "Make the invitation");
    assert_eq!(asks, ["POST /api/v1/admin/shares"]);
    // It is there until somebody has copied it, whatever they do meanwhile.
    press(&mut desk, "Jobs");
    press(&mut desk, "Sources");
    press(&mut desk, "Dana");
    let (_, copied) = press(&mut desk, "Copy the link");
    let link = copied.expect("something to send");
    assert!(link.starts_with("ferrex://share/"), "{link}");
    let said = desk.console.notices().last().map(|one| &*one.text);
    assert_eq!(said, Some("Copied"), "nobody can see it here again");
}

#[test]
fn a_line_below_any_page_leads_to_the_log() {
    let mut stage = Stage::new(1440.0, 900.0);
    let mut desk = desk();
    // The menu says "Log" too.
    let effects = desk.update(Message::Strip);
    let kept = effects
        .iter()
        .any(|one| matches!(one, Effect::KeepPanes(_)));
    assert!(kept, "the strip stays open next time");
    press(&mut stage, &mut desk, "3 titles have new artwork");
    assert_eq!(desk.page(), Page::Log);
    let place = stage.find(desk.view(&Kit::new(1.0)), "The whole line");
    assert!(place.is_some(), "the line explains itself there");
}

#[test]
fn whoever_is_led_to_a_setting_types_at_once() {
    use ferrex_console::health::Remedy;
    let mut stage = Stage::new(1440.0, 900.0);
    let mut desk = desk();
    let key = "metadata.tmdb_key".to_owned();
    let help = Remedy::OpenSetting { key: key.clone() };
    let effects = act(&mut desk, Do::Remedy(help));
    assert!(effects.contains(&desk::Effect::Show(key.clone())));
    let kit = Kit::new(1.0);
    let row = format!("setting:{key}");
    stage.operate(desk.view(&kit), focus::inside::<()>(row));
    let said = stage.letter(desk.view(&kit), "7");
    let typed = said.iter().any(|one| {
        let Message::Desk(Do::Type(to, text)) = one else {
            return false;
        };
        *to == key && text == "7"
    });
    assert!(typed, "{said:?}");
}

#[test]
fn what_came_of_a_try_can_be_seen_in_a_small_window() {
    use draft::ANSWER;
    let mut desk = desk();
    act(&mut desk, Do::Open(Page::Sources));
    act(&mut desk, Do::WriteSource(None));
    let effects = act(&mut desk, Do::TrySource);
    assert_eq!(effects, [desk::Effect::Reveal(ANSWER)]);
    let kit = Kit::new(LARGE);
    let seen = |stage: &mut Stage, desk: &Window| {
        let answer = stage.find(desk.view(&kit), Id::new(ANSWER));
        answer.map_or(0.0, |one| one.height)
    };
    let whole = seen(&mut Stage::new(900.0, 2000.0), &desk);
    let mut stage = Stage::new(900.0, 640.0);
    assert!(seen(&mut stage, &desk) < whole, "the fields take the room");
    stage.operate(desk.view(&kit), focus::show::<()>(ANSWER));
    assert_eq!(seen(&mut stage, &desk), whole);
}

#[test]
fn an_explanation_nobody_asked_for_does_not_cover_the_setting() {
    let mut stage = Stage::new(1440.0, 900.0);
    let mut desk = desk();
    let key = "scanning.watch.every";
    act(&mut desk, Do::Open(Page::Libraries));
    act(&mut desk, Do::Tab(Tab::Scanning));
    act(&mut desk, Do::Type(key.into(), "5".into()));
    let mut explains = |desk: &Window, text: f32| {
        let words = "Keep it in your flake";
        stage.find(desk.view(&Kit::new(text)), words).is_some()
    };
    assert!(explains(&desk, USUAL));
    assert!(!explains(&desk, LARGE), "it lies over the field there");
    act(&mut desk, Do::Look(Subject::Setting(key.into())));
    assert!(explains(&desk, LARGE), "somebody wants to see it");
}

#[test]
fn escape_shuts_details_over_the_work_but_drops_no_form() {
    let mut stage = Stage::new(900.0, 640.0);
    let mut desk = desk();
    let escape = |stage: &mut Stage, desk: &mut Window| {
        let view = desk.view(&Kit::new(USUAL));
        let said = stage.key(view, Named::Escape, Modifiers::empty());
        for message in said {
            desk.update(message);
        }
    };
    act(&mut desk, Do::Look(Subject::Library(libraries().all[1].id)));
    escape(&mut stage, &mut desk);
    assert_eq!(desk.subject, None);

    act(&mut desk, Do::Open(Page::People));
    act(&mut desk, Do::WriteAccount(None));
    act(&mut desk, Do::EditAccount(Edit::Name("Dora".into())));
    escape(&mut stage, &mut desk);
    assert!(desk.account.is_some(), "somebody was typing");
    press(&mut stage, &mut desk, "Close");
    assert!(desk.account.is_none(), "the button drops it");
}

#[test]
fn details_that_are_pushed_shut_open_again_with_the_next_row() {
    let mut stage = Stage::new(1440.0, 900.0);
    let mut desk = desk();
    let kit = Kit::new(1.0);
    press(&mut stage, &mut desk, "Activity");
    press(&mut stage, &mut desk, "Spirited Away");
    stage.operate(
        desk.view(&kit),
        focus::on::<()>("seam:activity.details".to_owned()),
    );
    let said = stage.key(desk.view(&kit), Named::Enter, Modifiers::empty());
    for message in said {
        desk.update(message);
    }
    assert_eq!(desk.subject, None);
    press(&mut stage, &mut desk, "Spirited Away");
    let why = stage.find(desk.view(&kit), "Why it is not the original");
    assert!(why.is_some());
}

#[test]
fn a_health_poll_keeps_the_streams_in_place_in_a_narrow_window() {
    let mut desk = desk();
    let mut stage = Stage::new(760.0, 740.0);
    let kit = Kit::new(1.0);
    let before = stage.find(desk.view(&kit), "Watching now").unwrap();
    let mut healthy = ferrex_console::sample::health();
    healthy.needs.clear();
    act(&mut desk, Do::Answered(Ask::Health, ok(&healthy)));
    assert!(stage.find(desk.view(&kit), "Everything is well").is_some());
    assert_eq!(stage.find(desk.view(&kit), "Watching now"), Some(before));
    act(
        &mut desk,
        Do::Answered(Ask::Health, ok(&ferrex_console::sample::health())),
    );
    assert_eq!(stage.find(desk.view(&kit), "Watching now"), Some(before));
    assert!(desk.console.alert().is_none());
}

#[test]
fn a_setting_waits_until_it_is_applied() {
    let mut stage = Stage::new(1440.0, 900.0);
    let mut desk = desk();
    press(&mut stage, &mut desk, "Libraries");
    press(&mut stage, &mut desk, "Folders and scanning");
    let kit = Kit::new(1.0);
    let top = stage.find(desk.view(&kit), "Apply").unwrap().y;
    assert!(press(&mut stage, &mut desk, "Apply").is_empty());
    act(
        &mut desk,
        Do::Type("scanning.watch.every".into(), "soon".into()),
    );
    assert_eq!(stage.find(desk.view(&kit), "Apply").unwrap().y, top);
    assert!(press(&mut stage, &mut desk, "Apply").is_empty());
    act(
        &mut desk,
        Do::Type("scanning.watch.every".into(), "5".into()),
    );
    assert!(desk.has_drafts());
    let effects = press(&mut stage, &mut desk, "Apply");
    assert_eq!(asked(&effects), ["PUT /api/v1/admin/settings"]);
    let applied = settings(&[("scanning.watch.every", Value::from("5m"))]);
    act(&mut desk, Do::Answered(Ask::Apply, ok(&applied)));
    assert!(!desk.has_drafts());
    assert_eq!(stage.find(desk.view(&kit), "Apply").unwrap().y, top);
}

/// Walk the same path as a server operator. Comparing an edition sends no
/// change until the reviewed revision and the exact release are confirmed.
#[test]
fn review_music_album_editions_in_the_desktop_console() {
    use ferrex_console::{
        review::{
            Group, ReleaseCount,
            music::{self, Album, Candidate, Track},
        },
        sample::review,
    };
    let mut stage = Stage::new(1440., 900.);
    let mut desk = desk();
    go(&mut desk, Do::Open(Page::Review));
    let ask = act(&mut desk, Do::ReviewGroup(Group::Unmatched))
        .into_iter()
        .find_map(|effect| match effect {
            desk::Effect::Ask(request) => Some(request.ask),
            _ => None,
        })
        .unwrap();
    let library = Uuid::from_u128(5501);
    let album = Uuid::from_u128(5502);
    let selected = Uuid::from_u128(5503);
    let row = ReleaseCount {
        library,
        name: "Records".into(),
        pending: 0,
        repairs: 0,
        moves: 0,
        music: 2,
        music_decided: 0,
    };
    let mut known = review();
    known.releases = vec![row.clone()];
    act(&mut desk, Do::Answered(ask, ok(&known)));
    let open = desk.review_row(&row);
    let read = act(&mut desk, open)
        .into_iter()
        .find_map(|e| match e {
            desk::Effect::Ask(r) if r.path == music::PATH => Some(r),
            _ => None,
        })
        .unwrap();
    assert!(desk.console.access.allows(read.method, &read.path));
    let query: music::Request =
        serde_json::from_str(read.body.as_deref().unwrap()).unwrap();
    assert!(
        query.library == library && !query.decided && query.decision.is_none()
    );
    let songs = [
        "Airwaves",
        "Low Tide",
        "The Crossing",
        "East of the Wharf",
        "Still Water",
    ];
    let tracks = songs
        .iter()
        .enumerate()
        .map(|(i, t)| Track {
            disc: 1,
            position: i as u32 + 1,
            title: (*t).into(),
            artist: "The Lamps".into(),
            duration_ms: Some(180_000 + i as u64 * 17_000),
        })
        .collect::<Vec<_>>();
    let edition = |id, media: &str| Candidate {
        id,
        artist: "The Lamps".into(),
        title: "Harbour".into(),
        edition: media.into(),
        tracks: tracks.clone(),
        selectable: true,
        differences: vec![
            "The local tags do not specify a country or format.".into(),
        ],
    };
    let mut copies = tracks.clone();
    copies[2].duration_ms = Some(213_000);
    let one = Album {
        album,
        revision: 9,
        artist: "The Lamps".into(),
        title: "Harbour".into(),
        edition: "1998".into(),
        tracks: copies,
        reason: "Two editions have the same track order.".into(),
        diagnostic: None,
        cover: None,
        chosen: None,
        skipped: false,
        candidates: vec![
            edition(selected, "1998 · United Kingdom · CD · BRK 013"),
            edition(Uuid::from_u128(5504), "1998 · Canada · CD · BRK 017"),
        ],
    };
    let mut two = one.clone();
    two.album = Uuid::from_u128(5505);
    two.title = "After the Rain".into();
    two.artist = "Sylvia Stone".into();
    two.candidates.clear();
    two.reason = "No edition found".into();
    let mut rows = music::Page {
        lookup_disabled: false,
        filters: Some(Default::default()),
        items: vec![one, two],
        next: None,
    };
    act(&mut desk, Do::Answered(read.ask, ok(&rows)));
    let picture = |stage: &mut Stage,
                   desk: &Window,
                   name: &str,
                   width: u32,
                   height: u32,
                   scale: f32| {
        let kit = Kit::new(scale);
        stage.reset(Size::new(width as f32, height as f32));
        if let Some(folder) = std::env::var_os("FERREX_CONSOLE_PICTURES") {
            for _ in 0..5 {
                stage.draw(desk.view(&kit));
            }
            let bytes = stage.draw(desk.view(&kit));
            let picture =
                image::RgbaImage::from_raw(width, height, bytes).unwrap();
            let path = PathBuf::from(folder).join(format!("{name}.png"));
            picture.save(path).unwrap();
        }
        assert!(stage.find(desk.view(&kit), "Album matches").is_some());
        let [ready, waiting, art] = ["Ready", "Waiting", "No cover"]
            .map(|button| stage.find(desk.view(&kit), button).unwrap());
        assert!(
            (ready.y - art.y).abs() < 1. && (ready.y - waiting.y).abs() < 1.,
            "Filter row at {width} px, {scale} scale: {ready:?}, {waiting:?}, {art:?}"
        );
        assert!(
            ready.x + ready.width <= waiting.x
                && waiting.x + waiting.width <= art.x
        );
    };
    picture(&mut stage, &desk, "album-review-small", 1000, 700, LARGE);
    picture(&mut stage, &desk, "album-review", 1440, 900, USUAL);
    for label in ["Ready", "No cover"] {
        let effects = press(&mut stage, &mut desk, label);
        assert_eq!(asked(&effects), [format!("POST {}", music::PATH)]);
        let read = effects
            .into_iter()
            .find_map(|e| match e {
                Effect::Desk(desk::Effect::Ask(r)) => Some(r),
                _ => None,
            })
            .unwrap();
        let query: music::Request =
            serde_json::from_str(read.body.as_deref().unwrap()).unwrap();
        assert!(query.decision.is_none() && query.after.is_none());
        let f = query.filters.unwrap();
        assert_eq!(f.stage, Some(music::ReviewStage::Ready));
        assert_eq!(f.missing_cover, label == "No cover");
        rows.filters = Some(f);
        rows.items.truncate(1);
        act(&mut desk, Do::Answered(read.ask, ok(&rows)));
    }
    picture(&mut stage, &desk, "album-ready", 1440, 900, USUAL);
    assert!(
        asked(&press(&mut stage, &mut desk, "Use this edition")).is_empty()
    );
    assert!(desk.console.review.albums.confirmation().is_some());
    picture(&mut stage, &desk, "album-confirm-small", 1000, 700, LARGE);
    let kit = Kit::new(LARGE);
    for label in ["Confirm", "Cancel"] {
        let button = stage.find(desk.view(&kit), label).unwrap();
        assert!(
            button.y >= 147.0 && button.y + button.height < 648.0,
            "{label} {button:?}"
        );
    }
    stage.reset(Size::new(1440.0, 900.0));
    assert!(asked(&press(&mut stage, &mut desk, "Cancel")).is_empty());
    assert!(desk.console.review.albums.confirmation().is_none());
    assert!(
        asked(&press(&mut stage, &mut desk, "Use this edition")).is_empty()
    );
    let effects = press(&mut stage, &mut desk, "Confirm");
    assert_eq!(asked(&effects), [format!("POST {}", music::PATH)]);
    let request = effects
        .into_iter()
        .find_map(|e| match e {
            Effect::Desk(desk::Effect::Ask(r)) => Some(r),
            _ => None,
        })
        .unwrap();
    let query: music::Request =
        serde_json::from_str(request.body.as_deref().unwrap()).unwrap();
    let choice = query.decision.unwrap();
    assert_eq!(choice.album, album);
    assert_eq!(choice.revision, 9);
    assert_eq!(choice.action, music::Action::Choose(selected));
}
