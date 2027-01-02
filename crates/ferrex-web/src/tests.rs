//! Draws every page with a sample household, without a browser. How it looks
//! and works in one is what `trial.py` finds out.

use crate::{bench::Bench, frame::Frame, look, seam::Panes, sign_in::State};
use dioxus::prelude::*;
use ferrex_console::{
    access::Access,
    activity,
    ask::Ask,
    browser::Person,
    clock::Clock,
    connections::{
        By, Connections, Part,
        draft::{Blank, Edit, Way},
    },
    desk::{Desk, Message, Place, Subject, Tab},
    health::{Need, Remedy},
    libraries::Libraries,
    page::Page,
    question::Question,
    sample::{
        NOW, account, answer, changes, coverage, devices, health, history,
        jobs, key, libraries, new_key, news, offers, only_people, only_reads,
        origins, people, place, settle, shares, unclear,
    },
    sharing::draft as share,
    sources::{catalogue, draft, rules, viewers::Who},
};
use ferrex_design::palette::{Palette, Rgb};

/// What somebody may do, and what happens before the console is drawn.
#[derive(Clone)]
struct Happens(Access, Vec<Message>);

/// Draws the console after some more has happened.
fn draw(happens: Vec<Message>) -> String {
    let happens = news().into_iter().chain(happens).collect();
    draw_for(Access::all(), happens)
}

/// Draws the console of somebody.
fn draw_for(access: Access, happens: Vec<Message>) -> String {
    let happens = Happens(access, happens);
    let mut dom = VirtualDom::new(stage).with_root_context(happens);
    dom.rebuild_in_place();
    dioxus_ssr::render(&dom)
}

fn stage() -> Element {
    use_context_provider(|| {
        let Happens(access, happens) = consume_context();
        let person = Person {
            name: "Anna".into(),
            access: access.clone(),
        };
        let place = Place {
            server: "attic".into(),
            person: "Anna".into(),
        };
        let mut desk = Desk::new(place, access);
        let begin = Message::Tick(Clock::new(NOW, 60));
        for message in std::iter::once(begin).chain(happens) {
            // Whatever a page asks for is there when it is drawn.
            let effects = desk.update(message);
            settle(&mut desk, effects);
        }
        Bench {
            state: Signal::new(State::In(person)),
            security: Signal::new(false),
            keeping_codes: Signal::new(false),
            visit: Signal::new(0),
            desk: Signal::new(desk),
            panes: Signal::new(Panes::default()),
            log: Signal::new(true),
            leaving: Signal::new(false),
        }
    });
    rsx! { Frame {} }
}

fn shows(page: &str, words: &[&str]) {
    for one in words {
        assert!(
            page.contains(one),
            "missing {one:?} in the rendered console"
        );
    }
}

/// The page has no button with one of these words.
fn offers_none(page: &str, words: &[&str]) {
    for one in words {
        let button = format!("aria-label=\"{one}\"");
        assert!(!page.contains(&button), "there is {one:?} in {page}");
    }
}

#[test]
fn every_page_is_drawn_and_none_says_less_than_its_name() {
    for access in [Access::all(), only_reads(), only_people()] {
        for (heading, pages) in access.menu() {
            for page in pages {
                let tabs = access.tabs(page).map(Message::Tab);
                for open in std::iter::once(Message::Open(page)).chain(tabs) {
                    let happens = vec![Message::Open(page), open.clone()];
                    let drawn = draw_for(access.clone(), happens);
                    shows(&drawn, &[page.title(), heading, "attic"]);
                    let waits = drawn.contains("Asking the server");
                    assert!(!waits, "{open:?} waits for {access:?}");
                }
            }
        }
    }
    let overview = draw(vec![]);
    shows(
        &overview,
        &["Spirited Away", "Two things need you", "Account security"],
    );
    shows(&overview, &["Storage", "Last 24 hours"]);
    assert!(!overview.contains("/mnt/archive is almost full"));
    let issues = draw(vec![Message::Issues(true)]);
    shows(
        &issues,
        &[
            "role=\"dialog\"",
            "Server issues",
            "/mnt/archive is almost full",
        ],
    );
    shows(&overview, &["Scanning, 25%"]);
}

#[test]
fn whatever_is_chosen_is_explained_beside_the_page() {
    let look = Message::Look;
    let failed = jobs().failed.remove(0).which;
    let phone = devices()[1].id.to_string();
    let covered = Ask::Coverage(phone.clone());
    let covered = Message::Answered(covered, Ok((200, answer(&coverage()))));
    let backup = "ferrex-20261224-030000-schedule.tar";
    for (page, subject, more, words) in [
        (
            Page::Activity,
            Subject::Stream(key(2)),
            None,
            "Why it is not the original",
        ),
        (Page::Jobs, Subject::Failure(failed), None, "Try again"),
        (Page::Log, Subject::Line(238), None, "The whole line"),
        (
            Page::Backups,
            Subject::Backup(backup.into()),
            None,
            "Restore",
        ),
        (
            Page::Playback,
            Subject::Device(phone),
            Some(covered),
            "Why files are not played as they are",
        ),
    ] {
        let happens = [Message::Open(page), look(subject)];
        let drawn = draw(happens.into_iter().chain(more).collect());
        shows(&drawn, &["aria-label=\"Details\"", words]);
    }
    let drawn = draw(vec![
        Message::Open(Page::Libraries),
        Message::Tab(Tab::Scanning),
        look(Subject::Setting("scanning.watch.every".into())),
    ]);
    shows(&drawn, &["aria-label=\"Details\"", "Keep it in your flake"]);
}

#[test]
fn a_converter_that_does_not_work_leads_to_the_documentation() {
    let drawn = draw(vec![Message::Open(Page::Playback)]);
    let link = format!("href=\"{}\"", activity::HELP);
    shows(&drawn, &["GTX 1050 cannot be used", &link, "noreferrer"]);
}

#[test]
fn a_library_shows_its_scan_and_is_put_together_from_folders() {
    let films = libraries().all[1].id;
    let drawn = draw(vec![Message::Look(Subject::Library(films))]);
    shows(
        &drawn,
        &["Scanning, 312 of 1,204 folders", "Paddington 2 (2017)"],
    );
    shows(&drawn, &["Last scans", "/mnt/archive", "Start over"]);
    let begin = Ask::Folders(String::new());
    let drawn = draw(vec![
        Message::Open(Page::Libraries),
        Message::WriteLibrary(None),
        Message::Answered(begin, Ok((200, answer(&place())))),
    ]);
    shows(&drawn, &["New library", "Concerts", "Take this folder"]);
}

#[test]
fn a_library_without_a_folder_is_shown_with_its_titles() {
    let mut all = libraries();
    let films = &mut all.all[0];
    (films.bytes, films.ended) = (0, Vec::new());
    films.folders.clear();
    let look = Subject::Library(films.id);
    all.all.truncate(1);
    all.disks.clear();
    let news = Message::Answered(Ask::Libraries, Ok((200, answer(&all))));
    let drawn = draw(vec![Message::Look(look), news]);
    shows(
        &drawn,
        &[
            "1 library",
            "318 films",
            "It has no folder, only titles from sources",
            "It has none. All of its titles come from sources.",
        ],
    );
    assert!(!drawn.contains("Where they are"), "there is no disk");
    offers_none(&drawn, &["Scan now", "Start over"]);
    // There are sources, so a new one can be like that.
    let open = Message::Open(Page::Libraries);
    let form = draw(vec![open, Message::WriteLibrary(None)]);
    shows(
        &form,
        &["Without a folder, only titles from sources get in"],
    );
}

#[test]
fn a_file_is_compared_with_the_titles_it_could_be() {
    let drawn = draw(vec![Message::Open(Page::Review)]);
    shows(
        &drawn,
        &["Two films have this title", "The length points to 2006"],
    );
    shows(&drawn, &["Would settle it", "0:07", "Use The Fall (2006)"]);
    shows(&drawn, &["Name the folder like this in Film finder:"]);
    let other = [Message::Open(Page::Review), Message::ChooseTitle(652_004)];
    shows(&draw(other.to_vec()), &["Use The Fall (2019)"]);
    let more = [Message::Open(Page::Review), Message::Also("export".into())];
    shows(
        &draw(more.to_vec()),
        &["2 files", "Nothing fits well", "Ignore"],
    );
}

#[test]
fn a_title_of_a_source_stands_beside_what_it_could_be() {
    let drawn = draw(vec![Message::Unclear(None, None)]);
    shows(&drawn, &["From sources", "42 to look at", "At North TV"]);
    shows(&drawn, &["EN | The Fall 4K", "Use The Fall (2006)"]);
    shows(&drawn, &["Would add 4K", "TMDB 14784", "Leave it out"]);
    shows(&drawn, &["The rules take it as soon as you choose."]);
    shows(&drawn, &["Open North TV", "Look again"]);
    offers_none(&drawn, &["Copy the path"]);
    shows(&drawn, &["title=\"Playback markers\""]);
    let other = Message::ChooseTitle(652_004);
    let drawn = draw(vec![Message::Unclear(None, None), other]);
    shows(&drawn, &["Use The Fall (2019)", "is not in your libraries"]);
    let more = Message::Also(unclear()[1].id.to_string());
    let drawn = draw(vec![Message::Unclear(None, None), more]);
    shows(&drawn, &["2 titles", "Leave them out"]);
}

#[test]
fn playback_markers_open_from_the_menu_without_a_review_queue() {
    let page = Page::named("playback-markers").unwrap();
    let editor = Access::new(false, ["libraries:update"]);
    let drawn = draw_for(editor, vec![Message::Open(page)]);
    shows(
        &drawn,
        &[
            "work playback-markers",
            "title=\"Playback markers\"",
            "The Last Reel",
            "Analyze library",
        ],
    );
    assert!(!drawn.contains("Review titles"));
    let other = Access::new(false, ["libraries:scan"]);
    let refused = draw_for(other, vec![Message::Open(page)]);
    shows(&refused, &["Your account may not see this"]);
    assert!(!refused.contains("title=\"Playback markers\""));
    assert!(!refused.contains("The Last Reel"));

    let mut all = libraries();
    all.all.clear();
    let none = draw(vec![
        Message::Open(page),
        Message::Answered(Ask::Libraries, Ok((200, answer(&all)))),
    ]);
    shows(&none, &["No video libraries available", "Open Libraries"]);
    offers_none(&none, &["Analyze library"]);
    assert!(!none.contains("The Last Reel"));
}

#[test]
fn playback_markers_show_coverage_protected_scenes_and_confirmation() {
    use ferrex_console::{
        review::markers::{Action, Field, ScanMarkers},
        sample::marker_file,
    };
    let edit = Message::MarkerReview;
    let list = vec![Message::Open(Page::PlaybackMarkers)];
    let library = draw(list.clone());
    shows(
        &library,
        &[
            "Library coverage",
            "Files with reports",
            "Estimated analysis reads",
            "The Last Reel",
            "Save library settings",
            "Analyze library",
            "Cache limit (MiB)",
        ],
    );
    let mut confirm = list.clone();
    confirm.push(edit(Action::Scan(ScanMarkers::Analyze)));
    shows(&draw(confirm), &["318 files", "Go back", "Estimated reads"]);
    let mut file = list.clone();
    file.push(edit(Action::Select(marker_file().file_id)));
    file.push(edit(Action::Suggestion(0)));
    let editor = draw(file.clone());
    shows(
        &editor,
        &[
            "Possible extra scene",
            "Segment 3",
            "1:59:25",
            "1:59:45",
            "Unsaved changes",
            "Preview",
            "Analyze file",
            "Check start",
            "Check end",
        ],
    );
    offers_none(&editor, &["Save for this file"]);
    let restricted = Access::new(false, ["libraries:update"]);
    offers_none(
        &draw_for(restricted, file.clone()),
        &["Check start", "Check end", "Check finish"],
    );
    file.push(edit(Action::Audition(Field::Start(0))));
    let strip = draw(file.clone());
    shows(
        &strip,
        &[
            "Start of segment 1",
            "1:49:59.96",
            "1:50:00.04",
            "data:image/jpeg;base64,",
            "Back to editing",
        ],
    );
    file.push(edit(Action::UseFrame(0)));
    file.push(edit(Action::Preview));
    let preview = draw(file);
    shows(
        &preview,
        &["Markers to save", "Save for this file", "1:49:59.96"],
    );
    offers_none(&preview, &["data:image/jpeg;base64,"]);
    let reader = Access::new(false, ["libraries:scan"]);
    offers_none(
        &draw_for(reader, list),
        &[
            "Playback markers",
            "Analyze library",
            "Save library settings",
        ],
    );
}

#[test]
fn a_change_says_who_made_it_and_what_was_different() {
    let first = changes().changes.remove(0).id;
    let drawn = draw(vec![
        Message::Open(Page::People),
        Message::Tab(Tab::Changes),
        Message::Answered(Ask::Changes(1), Ok((200, answer(&changes())))),
        Message::Look(Subject::Change(first)),
    ]);
    shows(&drawn, &["Changed the library Films", "The server itself"]);
    shows(
        &drawn,
        &["/mnt/media/films, /mnt/archive/films", "Show older"],
    );
}

#[test]
fn what_somebody_may_do_is_told_and_decided() {
    let clara = people().accounts.remove(2).id;
    let look = Message::Look(Subject::Account(clara));
    let drawn = draw(vec![look.clone()]);
    shows(&drawn, &["Allowed by Anna: Shares with Ben", "All rights"]);
    shows(&drawn, &["Signed in from 192.168.1.24"]);
    assert!(!drawn.contains("Run jobs"), "nothing was decided about it");
    let drawn = draw(vec![look.clone(), Message::AllRights(true)]);
    shows(
        &drawn,
        &["Run jobs", "Not in the role Viewer", "Fewer rights"],
    );
    let drawn = draw(vec![look, Message::WriteAccount(Some(clara))]);
    shows(&drawn, &["As the role says", "Deny", "Not on school days"]);
    let viewer = "Play films and series, host watch parties, join watch \
                  parties.";
    shows(&drawn, &[viewer]);
}

#[test]
fn whoever_only_looks_finds_no_button_that_changes_something() {
    let clara = people().accounts.remove(2).id;
    let failed = jobs().failed.remove(0).which;
    let backup = "ferrex-20261224-030000-schedule.tar".to_owned();
    let every = "scanning.watch.every".to_owned();
    for (page, subject, words, buttons) in [
        (
            Page::People,
            Subject::Account(clara),
            "Signed in from 192.168.1.24",
            &["Add a person", "Delete", "Change"][..],
        ),
        (
            Page::Activity,
            Subject::Stream(key(2)),
            "Why it is not the original",
            &["Stop"],
        ),
        (
            Page::Jobs,
            Subject::Failure(failed),
            "Every day",
            &["Try again", "Forget", "Run now"],
        ),
        (
            Page::Backups,
            Subject::Backup(backup),
            "When and where",
            &["Bring one in", "Back up now", "Restore", "Delete"],
        ),
        (
            Page::Libraries,
            Subject::Setting(every),
            "Your account may not change it.",
            &["Add a library"],
        ),
    ] {
        let happens = vec![Message::Open(page), Message::Look(subject)];
        let drawn = draw_for(only_reads(), happens);
        shows(&drawn, &["aria-label=\"Details\"", words]);
        offers_none(&drawn, buttons);
    }
    let settings = draw_for(only_reads(), vec![Message::Open(Page::Network)]);
    // The phone apps name both the page and this setting.
    shows(&settings, &["<b>Web address</b>", "Read only"]);
    let overview = draw_for(only_reads(), vec![]);
    shows(&overview, &["Spirited Away", "<h2>Last 24 hours</h2>"]);
    assert!(!overview.contains("<h2>Storage</h2>"), "{overview}");
}

#[test]
fn an_administrator_can_go_on_without_backups_that_are_missing() {
    let mut now = health();
    now.needs.push(Need {
        key: "backup:missed".into(),
        title: "The backups are gone".into(),
        remedy: Some(Remedy::OpenBackups),
        ..now.needs[1].clone()
    });
    let hears = Message::Answered(Ask::Health, Ok((200, answer(&now))));
    let mut happens = vec![Message::Open(Page::Backups), hears];
    let closed = draw_for(Access::all(), happens.clone());
    assert!(!closed.contains("The backups are gone"));
    happens.push(Message::Issues(true));
    let keep = "Keep what is there now";
    let drawn = draw_for(Access::all(), happens.clone());
    shows(&drawn, &["The backups are gone", keep]);
    let drawn = draw_for(only_reads(), happens);
    shows(&drawn, &["The backups are gone"]);
    offers_none(&drawn, &[keep]);
}

#[test]
fn whoever_looks_after_people_decides_no_more_than_they_may() {
    let everybody = people().accounts;
    let [anna, clara] = [0, 2].map(|at| everybody[at].id);
    let look = |id| Message::Look(Subject::Account(id));
    let drawn = draw_for(only_people(), vec![look(clara)]);
    shows(&drawn, &["aria-label=\"Delete\"", "aria-label=\"Change\""]);
    let drawn = draw_for(only_people(), vec![look(anna)]);
    shows(&drawn, &["aria-label=\"Details\"", "Administrator"]);
    offers_none(&drawn, &["Delete", "Change"]);

    let adds = Access::new(false, ["users:create"]);
    let new = vec![Message::Open(Page::People), Message::WriteAccount(None)];
    let drawn = draw_for(adds, new);
    shows(&drawn, &["Signs in as", "somebody who only watches"]);
    assert!(!drawn.contains("They are"), "{drawn}");
}

#[test]
fn a_name_finds_somebody_and_words_can_be_looked_for_elsewhere() {
    let drawn = draw(vec![Message::Search("ann".into())]);
    shows(
        &drawn,
        &["Anna", "Person", "in what was watched", "in the log"],
    );
    let drawn = draw(vec![Message::Search("series".into())]);
    shows(&drawn, &["Library", "Look for it elsewhere"]);
}

#[test]
fn a_connection_says_what_is_wrong_and_what_helps() {
    let look = |part, id: &str| {
        let subject = Subject::Connection(part, id.into());
        draw(vec![Message::Look(subject)])
    };
    let drawn = look(Part::Program, "series-finder-b7xq");
    shows(
        &drawn,
        &["Nobody knows what /lessons is called here", "Enter it"],
    );
    shows(
        &drawn,
        &["/mnt/media/anime is in no library", "Add a library"],
    );
    // Nobody can ask one that somebody set up by hand whether it works.
    let drawn = look(Part::Program, "tv-recorder-k2fe");
    shows(&drawn, &["By hand", "Stalker (1979)", "New address"]);
    let issues = |part, id: &str| {
        draw(vec![
            Message::Look(Subject::Connection(part, id.into())),
            Message::Issues(true),
        ])
    };
    let target = "family-q2mn";
    let closed = look(Part::Target, target);
    assert!(!closed.contains("Messages do not arrive"));
    let drawn = issues(Part::Target, target);
    shows(
        &drawn,
        &[
            "role=\"dialog\"",
            "Messages do not arrive",
            "Ferrex keeps 3 messages",
        ],
    );
    let drawn = issues(Part::Key, "nightly-script-t4ze");
    shows(&drawn, &["is no administrator now", "Revoke"]);
    // With nothing connected, a tab says what it is good for.
    for part in Part::ALL {
        let nothing = Ok((200, answer(&Connections::default())));
        let drawn = draw(vec![
            Message::Open(Page::Connections),
            Message::Tab(part.tab()),
            Message::Answered(Ask::Connections, nothing),
        ]);
        shows(&drawn, &[part.title(), &part.invites(), part.add()]);
    }
}

#[test]
fn a_source_says_what_it_brings_and_what_it_needs() {
    let id = |at: usize| origins()[at].id;
    let open = |at| Message::OpenSource(id(at), Tab::Sources);
    let drawn = draw(vec![Message::Open(Page::Sources)]);
    // The list tells the most important thing about each of them.
    shows(
        &drawn,
        &[
            "23 to decide",
            "Looking through it",
            "Refuses its password",
            "Compare the digits",
            "Shared with",
            "Watching now",
            "Asks to get in",
        ],
    );
    shows(
        &drawn,
        &[
            "looked through 3 hours ago, next\u{a0}at\u{a0}04:00",
            "23 films need a decision",
            "Two films have this title",
            "fits its length",
            "14 today",
            "New releases",
            "41 times in 30 days, by 3 people",
        ],
    );
    shows(&drawn, &["1 of 2 streams in use", "Until 14 March 2027"]);
    shows(
        &drawn,
        &["Last look", "14 titles", "aria-label=\"Disconnect\""],
    );
    assert!(!drawn.contains("On their way"), "every film is there");
    let series = draw(vec![open(0), Message::ShowSeries(true)]);
    shows(&series, &["On their way", "Stay out"]);
    let end = Question::LeaveSource {
        id: id(0),
        name: "North TV".into(),
        friend: false,
    };
    let asked = draw(vec![open(0), Message::Ask(end)]);
    shows(
        &asked,
        &["Disconnect North TV?", "What people watched stays"],
    );

    // One that refuses its login asks for another one at once.
    let drawn = draw(vec![open(2)]);
    shows(&drawn, &["It refuses the user name and the password"]);
    shows(&drawn, &["Waits until then", "29 of its 41 films"]);
    shows(&drawn, &["Try it with the new password", "Try and save"]);
    offers_none(&drawn, &["Look again"]);
    // Its address can be another one too.
    shows(&drawn, &["aria-label=\"Change\""]);
    assert!(!drawn.contains("Newest from here"), "nothing comes now");

    // Nobody can do anything with one whose owner has not agreed yet.
    let drawn = draw(vec![open(3)]);
    shows(&drawn, &["aria-label=\"314 159\"", "What happens next"]);
    shows(&drawn, &["Ask again now", "Give it up"]);
    offers_none(&drawn, &["Disconnect", "Change", "Cinema Berg"]);
    assert!(!drawn.contains("Who may watch"), "that comes later");
    assert!(!drawn.contains("ferrex://"), "nobody can read that");
}

#[test]
fn a_source_is_connected_with_a_login_or_an_invitation() {
    let typed = |blank, text: &str| {
        Message::EditSource(draft::Edit(blank, text.into()))
    };
    let mut form = vec![
        Message::WriteSource(None),
        typed(draft::Blank::Address, "http://tv.example.org:8080"),
        typed(draft::Blank::User, "anna"),
        typed(draft::Blank::Password, "open sesame"),
    ];
    let drawn = draw(form.clone());
    shows(&drawn, &["Add a source", "New source", "Or the whole link"]);
    shows(&drawn, &["Which providers work", "Connect", "Cancel"]);
    assert!(drawn.contains("type=\"password\""), "nobody reads along");
    form.push(Message::TrySource);
    let clock = Clock::new(NOW, 60);
    shows(&draw(form), &[&account().say(&clock)]);
    let form = draw(vec![Message::JoinServer]);
    shows(
        &form,
        &["The whole link that they sent you", "Name of this server"],
    );
    shows(&form, &["Use it", "both of you see six digits"]);
    offers_none(&form, &["Try it"]);

    // The first thing to do after that is to say what should come in.
    let new = Message::OpenSource(origins()[1].id, Tab::Sources);
    let section = rules::Edit::Section("1".into(), true);
    let section = Message::Taking(rules::Action::Edit(0, section));
    let drawn = draw(vec![new.clone()]);
    shows(&drawn, &["4,120 titles so far", "Neu auf Deutsch"]);
    shows(&drawn, &["Nothing is chosen yet", "Its first rule"]);
    shows(&draw(vec![new, section]), &["Take them in", "films so far"]);

    // Before there is anything, the page says what there can be.
    let nothing = || Ok((200, answer(&Vec::<()>::new())));
    let drawn = draw(vec![
        Message::Open(Page::Sources),
        Message::Answered(Ask::Sources, nothing()),
        Message::Answered(Ask::Shares, nothing()),
    ]);
    shows(&drawn, &["Only your own files so far", "Connect it"]);
    shows(&drawn, &["Use the invitation", "Share with a friend"]);
}

#[test]
fn only_some_people_watch_from_a_source() {
    let id = origins()[0].id;
    let open = Message::OpenSource(id, Tab::Viewers);
    let some = draw(vec![open.clone()]);
    shows(&some, &["Only these people", "Watches from here now"]);
    shows(&some, &["Without a tick", "Last watched from here on"]);
    let chosen = |page: &str| {
        let boxes = page.matches("role=\"checkbox\" aria-checked=\"true\"");
        boxes.count()
    };
    assert_eq!(chosen(&some), 3, "Guest may not");
    let guest = people().accounts[3].id;
    let more = Message::LetWatch(id, Who::Account(guest, true));
    assert_eq!(chosen(&draw(vec![open, more])), 4);
}

#[test]
fn a_catalogue_says_what_becomes_of_every_title() {
    let id = origins()[0].id;
    let open = Message::OpenSource(id, Tab::Catalogue);
    let act = Message::Catalogue;
    let list = draw(vec![open.clone()]);
    shows(
        &list,
        &["12,340", "To decide", "Your picks", "Newest first"],
    );
    shows(&list, &["Beside your own file", "Which film?", "In French"]);
    shows(&list, &["You left it out", "All sections", "Crime"]);
    let all = offers(id);
    let first = all.iter().find(|one| one.title == "Annihilation");
    let look = Message::Look(Subject::Offer(first.unwrap().id));
    let drawn = draw(vec![open.clone(), look]);
    shows(&drawn, &["It is in Films", "takes it.", "Leave it out"]);
    shows(&drawn, &["Your own file, in Films", "plays first"]);
    shows(&drawn, &["Another film?", "Compare it", "At North TV"]);

    // Several can be decided about at once.
    let tick = |one: usize| act(catalogue::Action::Tick(all[one].id, true));
    let drawn = draw(vec![open.clone(), tick(0), tick(1), tick(2)]);
    shows(&drawn, &["3 films chosen", "Choose all 12,340"]);
    shows(&drawn, &["Take 3 films", "Leave out", "Clear"]);
    let words = act(catalogue::Action::Find("heat".into()));
    shows(&draw(vec![open, words]), &["value=\"heat\""]);
}

#[test]
fn rules_say_what_they_bring_and_what_a_change_does() {
    let id = origins()[0].id;
    let edit = |edit| Message::Taking(rules::Action::Edit(0, edit));
    let mut steps = vec![Message::OpenSource(id, Tab::Taking)];
    let known = draw(steps.clone());
    shows(
        &known,
        &["They bring 691 titles", "New releases and 4K films"],
    );
    shows(&known, &["At least 720p, spoken in German or English"]);
    shows(&known, &["What you chose yourself", "14 left out"]);
    shows(&known, &["Why the rest stays out", "11,705 films now"]);
    assert!(!known.contains("not applied yet"), "nobody changed any");
    offers_none(&known, &["Apply", "Discard"]);

    steps.push(edit(rules::Edit::Section("4".into(), true)));
    steps.push(edit(rules::Edit::Height(Some(1_080))));
    let changed = draw(steps.clone());
    shows(&changed, &["Rule for films", "Drama added", "Was 720p"]);
    shows(&changed, &["2 changes not applied yet", "Come in", "Leave"]);
    shows(&changed, &["214 films come in and 31 leave.", "Moonlight"]);
    shows(
        &changed,
        &["aria-label=\"Apply\"", "aria-label=\"Discard\""],
    );

    // Without a library for them, there is a way to one.
    let none = Ok((200, answer(&Libraries::default())));
    let none = Message::Answered(Ask::Libraries, none);
    steps.truncate(1);
    steps.extend([none, Message::Taking(rules::Action::Add)]);
    shows(&draw(steps), &["Choose a library"]);
}

#[test]
fn friends_share_with_an_invitation_once_both_have_agreed() {
    let all = shares();
    let open = |at: usize, tab| Message::OpenShare(all[at].id, tab);
    let drawn = draw(vec![open(0, Tab::Shared)]);
    shows(&drawn, &["Mira and family", "called Cinema Hill"]);
    shows(&drawn, &["Watched most", "Quiet Owl", "On 23 December"]);
    shows(&drawn, &["Their server makes these names up", "Free"]);
    shows(
        &drawn,
        &["2 at once", "31 January 2027", "End it", "Change"],
    );
    let end = Message::Ask(all[0].end());
    shows(
        &draw(vec![open(0, Tab::Shared), end]),
        &["role=\"alertdialog\"", "Mira and family"],
    );
    let given = draw(vec![open(0, Tab::Given)]);
    shows(&given, &["What Mira and family see", "Single titles"]);
    shows(&given, &["1,204", "Add or leave out a title"]);
    offers_none(&given, &["Save"]);
    let other = share::Edit::Height(None);
    let steps = vec![open(0, Tab::Given), Message::EditShare(other)];
    shows(&draw(steps), &["Save", "Cancel", "Until"]);

    let asks = draw(vec![open(1, Tab::Shared)]);
    shows(&asks, &["aria-label=\"271 828\"", "Theo asks to get in"]);
    shows(&asks, &["Refuse", "They are the same, let Theo in"]);
    offers_none(&asks, &["End it"]);
    let invited = draw(vec![open(2, Tab::Shared)]);
    shows(&invited, &["Make another one", "Take it back"]);
    let ended = draw(vec![open(3, Tab::Shared)]);
    shows(&ended, &["They ended it 2 days ago", "Invite again"]);
    offers_none(&ended, &["End it", "Change"]);

    // An invitation is seen once.
    let write = |blank, text: &str| {
        Message::EditShare(share::Edit::Text(blank, text.into()))
    };
    let library = libraries().all[0].id;
    let mut steps = vec![
        Message::WriteShare(None),
        write(share::Blank::Name, "Dana"),
        Message::EditShare(share::Edit::Library(library, true)),
    ];
    let form = draw(steps.clone());
    shows(&form, &["Share with a friend", "What Dana sees"]);
    shows(&form, &["Next, Dana gets a link", "Make the invitation"]);
    steps.push(Message::SaveShare);
    let made = draw(steps);
    shows(&made, &["ferrex://share/v1/", "Copy the link"]);
    shows(&made, &["It is shown only now", "Nobody gets in before"]);
}

#[test]
fn a_form_asks_for_what_it_needs_and_says_what_was_found() {
    let typed = |blank, text: &str| {
        Message::EditConnection(Edit::Text(blank, text.into()))
    };
    let form = |part: Part, more: Vec<Message>| {
        let open = [
            Message::Open(Page::Connections),
            Message::Tab(part.tab()),
            Message::Connect(part),
        ];
        draw(open.into_iter().chain(more).collect())
    };
    let discord = Message::EditConnection(Edit::By(By::Discord));
    let drawn = form(Part::Target, vec![discord]);
    shows(&drawn, &["open Integrations, then Webhooks", "Send a test"]);
    assert!(!drawn.contains("connection-password"), "Discord needs none");

    let address = typed(Blank::Address, "nas:8080");
    let mut look = vec![address, typed(Blank::Key, "0123"), Message::TryDraft];
    let drawn = form(Part::Program, look.clone());
    shows(&drawn, &["It is set up", "an API key in its settings"]);
    shows(
        &drawn,
        &["Film finder 3.14.2 answers", "In Films", "Connect"],
    );
    shows(&drawn, &["Ferrex did not find it", "Leave it out"]);
    let wrong = Edit::Folder("/movies-4k".into(), "/movies".into());
    look.push(Message::EditConnection(wrong));
    let drawn = form(Part::Program, look);
    shows(&drawn, &["In no library", "Leave it out"]);

    let by_hand = Message::EditConnection(Edit::Way(Way::Hand));
    let name = typed(Blank::Name, "TV recorder");
    let mut enter = vec![by_hand, name];
    let drawn = form(Part::Program, enter.clone());
    shows(
        &drawn,
        &["You see the address once", "http://192.168.1.5:3000"],
    );
    shows(&drawn, &["For all other programs", "call that a webhook"]);
    assert!(
        !drawn.contains("connection-key"),
        "it needs none from there"
    );
    enter.push(Message::SaveConnection);
    let drawn = form(Part::Program, enter);
    shows(&drawn, &["For a script", "Nobody can see it again", "Copy"]);
    shows(&drawn, &["Webhook or Notifications", "choose POST"]);

    let name = typed(Blank::Name, "Homepage");
    let drawn = form(Part::Key, vec![name.clone()]);
    shows(&drawn, &["You see the key once", "Make the key"]);
    let drawn = form(Part::Key, vec![name, Message::SaveConnection]);
    shows(&drawn, &[&new_key().key, "Nobody can see it again", "Copy"]);
}

#[test]
fn a_confirmation_floats_and_a_failure_waits_for_a_safe_dismissal() {
    let done = draw(vec![Message::Saved(Ok(true))]);
    shows(
        &done,
        &[
            "toast-region",
            "class=\"toast\"",
            "Saved",
            "Dismiss",
            "aria-live=\"polite\"",
        ],
    );
    assert!(!done.contains("role=\"alertdialog\""));
    let failure = Message::Saved(Err("There is no space".into()));
    let failed = draw(vec![failure.clone()]);
    shows(
        &failed,
        &[
            "inert",
            "role=\"alertdialog\"",
            "aria-modal=\"true\"",
            "There is no space",
            "Dismiss",
        ],
    );
    assert!(!failed.contains("class=\"notice"));
    assert!(
        failed.find("class=\"over\"").unwrap()
            > failed.find("class=\"bench\"").unwrap()
    );

    let remove = Message::Ask(Question::RemoveBackup {
        name: "a.tar".into(),
        made: "today".into(),
    });
    let pending = draw(vec![remove.clone(), failure.clone()]);
    shows(&pending, &["Delete the backup from today?"]);
    assert!(!pending.contains("There is no space"));
    let next = draw(vec![remove, failure, Message::No]);
    shows(&next, &["There is no space", "Dismiss"]);
    assert!(!next.contains("Delete the backup from today?"));
}

#[test]
fn a_question_and_a_change_wait_for_an_answer() {
    let question = Question::RemoveBackup {
        name: "a.tar".into(),
        made: "today".into(),
    };
    let drawn = draw(vec![Message::Ask(question)]);
    shows(&drawn, &["alertdialog", "Delete the backup from today?"]);
    let drawn = draw(vec![
        Message::Open(Page::Libraries),
        Message::Tab(Tab::Scanning),
        Message::Type("scanning.watch.every".into(), "5".into()),
    ]);
    shows(&drawn, &["1 change not applied yet", "Not applied yet"]);
}

#[test]
fn what_was_watched_is_listed_and_drawn() {
    let mut desk = Desk::default();
    let asked = desk.console.viewing.look_for(None, String::new());
    let heard =
        Message::Answered(asked[0].ask.clone(), Ok((200, answer(&history()))));
    let open = [Message::Open(Page::Activity), Message::Tab(Tab::History)];
    let drawn = draw(open.into_iter().chain([heard]).collect());
    shows(&drawn, &["Dark S01E04", "Show older ones", "Everybody"]);
    let open = [Message::Open(Page::Activity), Message::Tab(Tab::Statistics)];
    let drawn = draw(open.to_vec());
    shows(
        &drawn,
        &["Every day", "Hours of the week", "Picture converted"],
    );
    // For Tab the days are one stop, and so are the hours of each weekday.
    let values = drawn.split('<').filter(|one| one.contains("data-words"));
    let stops = values.filter(|one| one.contains("tabindex=\"0\""));
    assert_eq!(stops.count(), 8);
}

#[test]
fn all_rows_of_a_table_are_one_stop_for_tab() {
    let stops = |happens| {
        let drawn = draw(happens);
        let rows = drawn.split('<').filter(|one| one.contains("rowindex"));
        let stops = rows.filter(|one| one.contains("tabindex=\"0\""));
        stops.map(str::to_owned).collect::<Vec<_>>()
    };
    // The page has a table, and so has the log below every page.
    assert_eq!(stops(vec![Message::Open(Page::Log)]).len(), 2);
    let chosen = stops(vec![Message::Look(Subject::Line(238))]);
    let leads = |one: &String| one.contains("selected");
    assert!(chosen.len() == 2 && chosen.iter().all(leads), "{chosen:?}");
}

/// The desktop decides about colours and the width of a row, and the style sheet
/// of the browser repeats them.
#[test]
fn the_browser_has_the_colours_of_the_desktop() {
    let sheet = include_str!("../assets/console.css");
    let root = sheet.split_once(":root {").unwrap().1;
    let root = root.split_once('}').unwrap().0;
    let named = root.lines().filter_map(|line| {
        let (name, value) = line.trim().strip_prefix("--")?.split_once(": ")?;
        let is_size = ["edge", "measure", "rest"].contains(&name);
        let color = || Rgb::read(value.strip_suffix(';').unwrap_or(value));
        (!is_size).then(|| (name, color().expect(line)))
    });
    let named: Vec<_> = named.collect();
    assert_eq!(named, look::colors(&Palette::DRAWN));
    // Every other rule takes one of these, so that it changes with them. Only
    // shadows are black, and white makes a colour lighter.
    let rules = sheet.replace(root, "");
    let fixed = fixed_colours(&rules);
    assert!(fixed.is_empty(), "{fixed:?}");
    let caught = "a { color: #85c6c8ff; } #b { color: rgba(1, 2, 3, .5); } \
                  i { fill: oklch(50% .1 200); background: teal; } \
                  p { color: rgb(1 2 3); background: rgb(0 0 0 / .5); } \
                  u { color: #0a1; white-space: nowrap; background: #fff; }";
    let all = ["#85c6c8ff", "rgba(", "oklch(", "teal", "1 2 3)", "#0a1"];
    assert_eq!(fixed_colours(caught), all);

    let kit = include_str!("../../ferrex-player-kit/src/tokens.rs");
    let measure = kit.split_once("MEASURE: f32 = ").unwrap().1;
    let measure = measure.split_once(".0;").unwrap().0;
    assert!(root.contains(&format!("--measure: {measure}px;")));
}

/// Every colour that a rule does not take from the names in `:root`, except for
/// black and white.
fn fixed_colours(rules: &str) -> Vec<&str> {
    const FIXED: [&str; 26] = [
        "rgba(", "hsl(", "hsla(", "hwb(", "lab(", "lch(", "oklab(", "oklch(",
        "color(", "aqua", "blue", "brown", "cyan", "gold", "gray", "green",
        "grey", "lime", "navy", "orange", "pink", "purple", "red", "silver",
        "teal", "yellow",
    ];
    let mut found = Vec::new();
    for rule in rules.split([';', '{', '}']) {
        let Some((_, value)) = rule.split_once(": ") else {
            continue;
        };
        let words = value.split([' ', ',', ')', '\n']);
        // The name of a function ends with its bracket.
        for word in words.flat_map(|word| word.split_inclusive('(')) {
            let code = word.strip_prefix('#');
            if code.is_some_and(|code| !["000", "fff"].contains(&code))
                || FIXED.contains(&word)
            {
                found.push(word);
            }
        }
        let shades = value.split("rgb(").skip(1);
        found.extend(shades.filter(|shade| !shade.starts_with("0 0 0")));
    }
    found
}

/// A console that works in the trial has to work with the rules that the
/// server sends along.
#[test]
fn the_trial_is_as_strict_as_the_server() {
    let policy = |source: &str| {
        let from = source.find("default-src").unwrap();
        let last = "frame-ancestors 'none'";
        let to = source.find(last).unwrap() + last.len();
        let plain = source[from..to].replace(['"', '\\'], " ");
        plain.split_whitespace().collect::<Vec<_>>().join(" ")
    };
    let server = include_str!("../../ferrex-server/src/infra/web.rs");
    assert_eq!(policy(include_str!("../trial.py")), policy(server));
}

#[test]
fn playback_markers_show_season_scope_for_a_selected_episode_only() {
    use ferrex_console::{
        review::markers::{Action, ScanMarkers},
        sample::marker_series,
    };
    let series = marker_series();
    let edit = Message::MarkerReview;
    let mut steps = vec![
        Message::Open(Page::PlaybackMarkers),
        edit(Action::Open(series.library_id)),
    ];
    let buttons = ["Analyze season", "Cancel season scans"];
    offers_none(&draw(steps.clone()), &buttons);
    steps.push(edit(Action::Select(series.files[0].file_id)));
    let file = draw(steps.clone());
    shows(&file, &buttons);
    shows(
        &file,
        &[
            "Analyze file",
            "Cancel file scan",
            "Season 2",
            "12 files",
            "4.0 GB",
        ],
    );
    for (mode, title) in [
        (ScanMarkers::Analyze, "Start season analysis"),
        (ScanMarkers::Cancel, "Confirm cancellation"),
    ] {
        let mut confirm = steps.clone();
        confirm.push(edit(Action::Season(mode)));
        let prompt = draw(confirm);
        shows(
            &prompt,
            &[
                "North Station",
                "season 2",
                "12 files",
                "outside your search",
                "4.0 GB",
                title,
                "Go back",
            ],
        );
        offers_none(&prompt, &["Analyze library", "Analyze file"]);
    }
}

#[test]
fn playback_markers_show_reported_skips_and_require_confirmation_to_release_them()
 {
    use ferrex_console::{
        review::markers::{Action, Field},
        sample::reported_marker_file,
    };
    let edit = Message::MarkerReview;
    let file = vec![
        Message::Open(Page::PlaybackMarkers),
        edit(Action::Select(reported_marker_file().file_id)),
    ];
    let editor = draw(file.clone());
    shows(
        &editor,
        &[
            "After the Rain",
            "Timing reported",
            "1 timing report",
            "Credits · Missed scene",
            "1:50:00.8",
            "1:59:44.2",
            "Generated skip on hold",
            "Check skip start",
            "Check landing",
            "Dismiss reports",
        ],
    );
    let mut sample = file.clone();
    sample.push(edit(Action::Audition(Field::ReportTarget(0))));
    let strip = draw(sample);
    shows(
        &strip,
        &[
            "Reported landing",
            "This sample is read-only",
            "Back to reports",
            "Frame at 1:59:44.16",
        ],
    );
    assert!(!strip.contains("Set time to"));

    let mut confirm = file.clone();
    confirm.push(edit(Action::DismissReports));
    shows(
        &draw(confirm.clone()),
        &[
            "dismiss 1 timing report",
            "Keep timings and dismiss",
            "A held skip may become available again",
        ],
    );
    confirm.push(edit(Action::Confirm));
    let done = draw(confirm);
    shows(
        &done,
        &["Reports dismissed.", "The marker times are unchanged."],
    );
    offers_none(&done, &["Dismiss reports", "Check landing"]);

    let restricted = Access::new(false, ["libraries:update"]);
    let page = draw_for(restricted, news().into_iter().chain(file).collect());
    shows(&page, &["Credits · Missed scene", "Dismiss reports"]);
    offers_none(&page, &["Check skip start", "Check landing"]);
}

#[test]
fn playback_markers_show_work_pause_and_individual_failure_recovery() {
    use ferrex_console::{review::markers::Action, sample::marker_library};
    let edit = Message::MarkerReview;
    let open = Message::Open(Page::PlaybackMarkers);
    let running = draw(vec![open.clone()]);
    shows(
        &running,
        &[
            "Analyzing media",
            "<progress",
            "Files processed",
            "314 of 318",
            "313 succeeded",
            "1 retrying",
            "Analyzing credits",
            "Midnight Expressway.mkv",
            "Pause scans",
            "Retry failed",
        ],
    );
    let paused = draw(vec![open.clone(), edit(Action::Pause(true))]);
    shows(&paused, &["Scans paused", "Resume scans", "314 of 318"]);
    assert!(!paused.contains("Analyzing credits"));
    offers_none(&paused, &["Pause scans"]);
    let failed = marker_library()
        .files
        .into_iter()
        .find(|f| f.failed)
        .unwrap();
    let filtered = draw(vec![
        open.clone(),
        edit(Action::Failures(true)),
        edit(Action::Select(failed.file_id)),
    ]);
    shows(
        &filtered,
        &[
            "Show all files",
            &failed.name,
            "Scan failed",
            "Check the mount and file permissions.",
            "Attempt 4 of 4",
        ],
    );
    assert!(!filtered.contains("The Last Reel"));
    offers_none(&filtered, &["Pause scans", "Retry failed"]);
    let retry = draw(vec![open, edit(Action::RetryFailed)]);
    shows(&retry, &["1 failed file", "Go back", "Retry failed"]);
}
