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
        NOW, answer, changes, coverage, devices, health, history, jobs, key,
        libraries, new_key, news, offers, only_people, only_reads, origins,
        people, place, preview, settle, shares,
    },
    sharing::draft as share,
    sources::{catalogue, draft, rules},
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
fn playback_markers_show_coverage_protected_scenes_and_confirmation() {
    use ferrex_console::{
        review::markers::{Action, Field, ScanMarkers},
        sample::{marker_file, marker_library},
    };
    let edit = Message::MarkerReview;
    let list = vec![
        Message::Open(Page::Review),
        edit(Action::Open(marker_library().library_id)),
    ];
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
fn a_source_says_how_it_is_and_is_connected_with_a_login() {
    let open = Message::Open(Page::Sources);
    let list = draw(vec![open.clone()]);
    shows(
        &list,
        &[
            "They bring 653 films and 3,411 episodes",
            "Provider with 12,340 films and 1,120 series",
            "1 of 2 streams in use, access ends on 14 March 2027",
            "Looking through it, 4,120 titles so far",
            "It does not accept the user name and password",
            "Its owner has not agreed yet",
        ],
    );
    let id = origins()[0].id;
    let look = Message::Look(Subject::Source(id));
    let drawn = draw(vec![look.clone()]);
    shows(
        &drawn,
        &["Looked through 3 hours ago", "http://tv.example.org"],
    );
    shows(&drawn, &["Look again now", "13,460 titles", "Disconnect"]);
    shows(&drawn, &["Everybody", "This decides who may play them"]);
    assert!(!drawn.contains("Clara"), "there is nobody to choose");
    let some = Message::Look(Subject::Source(origins()[2].id));
    let drawn = draw(vec![some]);
    let (_, kept) = drawn.split_once("Who may watch").unwrap();
    shows(kept, &["Only these accounts", "Anna (you)", "Clara"]);
    let chosen = kept.matches("aria-checked=\"true\"").count();
    assert_eq!(chosen, 3, "only some accounts, and these are Anna and Ben");
    let end = Question::LeaveSource {
        id,
        name: "North TV".into(),
        friend: false,
    };
    let asked = draw(vec![look, Message::Ask(end)]);
    shows(
        &asked,
        &["Disconnect North TV?", "What people watched stays"],
    );

    let typed = |blank, text: &str| {
        Message::EditSource(draft::Edit(blank, text.into()))
    };
    let mut form = vec![
        open.clone(),
        Message::WriteSource(None),
        typed(draft::Blank::Address, "http://tv.example.org:8080"),
        typed(draft::Blank::User, "anna"),
        typed(draft::Blank::Password, "open sesame"),
    ];
    let drawn = draw(form.clone());
    shows(&drawn, &["Connect a provider", "Or the whole link", "Try"]);
    assert!(drawn.contains("type=\"password\""), "nobody reads along");
    form.push(Message::TrySource);
    shows(&draw(form), &["It works. It allows 2 streams at once."]);

    let nothing = Ok((200, answer(&Vec::<()>::new())));
    let nothing = Message::Answered(Ask::Sources, nothing);
    let drawn = draw(vec![open, nothing]);
    shows(
        &drawn,
        &["No source is connected", "changes nothing in your"],
    );
}

#[test]
fn titles_are_taken_from_a_catalogue_by_rules_or_one_by_one() {
    let id = origins()[0].id;
    let open = |tab| Message::OpenSource(id, tab);
    let list = draw(vec![open(Tab::Catalogue)]);
    shows(
        &list,
        &["Heat (1995)", "4K HDR", "Crime (1,812)", "Film shelf"],
    );
    shows(
        &list,
        &["You left it out", "On its way into your libraries"],
    );
    let all = offers();
    let look = |at: usize| Message::Look(Subject::Offer(all[at].id));
    let drawn = draw(vec![open(Tab::Catalogue), look(4)]);
    shows(&drawn, &["EN - Thief (1981)", "Leave it out", "Take it"]);
    shows(&drawn, &["It is another title"]);
    offers_none(&drawn, &["Let the rules decide"]);
    let drawn = draw(vec![open(Tab::Catalogue), look(3)]);
    shows(&drawn, &["Several titles fit its name, or none", "Take it"]);
    shows(&drawn, &["value=\"The Fall (2008)\"", "The Fall (2006)"]);
    shows(&drawn, &["Tarsem Singh \u{b7} 1:57", "Which title is it?"]);
    offers_none(&drawn, &["It is another title", "Leave it as it is"]);

    let act = Message::Taking;
    let mut steps = vec![open(Tab::Taking)];
    let known = draw(steps.clone());
    shows(&known, &["What is taken from North TV", "Nothing to save"]);
    shows(&known, &["2 of 5 sections are chosen", "Only what I pick"]);
    let edit = rules::Edit::Unsure(true);
    steps.push(act(rules::Action::Edit(0, edit)));
    let before = draw(steps.clone());
    assert!(!before.contains(&preview().say()), "nobody has asked");
    steps.push(act(rules::Action::Preview));
    let seen = draw(steps);
    shows(&seen, &[&preview().say(), "what people watched stays"]);
    // Without a library for them, there is a way to one.
    let none = Ok((200, answer(&Libraries::default())));
    let none = Message::Answered(Ask::Libraries, none);
    let steps = vec![open(Tab::Taking), none, act(rules::Action::Add(false))];
    shows(&draw(steps), &["Add a library"]);
    let words = catalogue::Action::Find("heat".into());
    let found = vec![open(Tab::Catalogue), Message::Catalogue(words)];
    shows(&draw(found), &["value=\"heat\""]);
}

#[test]
fn friends_share_with_an_invitation_once_both_have_agreed() {
    let friend = Message::Look(Subject::Source(origins()[3].id));
    let drawn = draw(vec![friend]);
    shows(&drawn, &["Its owner has not agreed yet", "314 159"]);
    shows(&drawn, &["The other owner sees the same ones"]);
    assert!(!drawn.contains("ferrex://"), "nobody can read that");
    let change = Message::WriteSource(Some(origins()[3].id));
    let form = draw(vec![Message::Open(Page::Sources), change]);
    shows(&form, &["Change Cinema Berg", "Most streams at once"]);
    offers_none(&form, &["Try", "Address", "Password"]);
    let form = draw(vec![Message::JoinServer]);
    shows(
        &form,
        &["Use an invitation", "Name of this server", "Use it"],
    );
    offers_none(&form, &["Try"]);

    let open = Message::OpenSource(origins()[0].id, Tab::Shared);
    let list = draw(vec![open]);
    shows(
        &list,
        &[
            "1 server may play from here",
            "2 streams at once, for 5 people, up to 1080p",
            "flat asks to get in",
            "They ended it 2 days ago",
        ],
    );
    let all = shares();
    let look = |at: usize| Message::Look(Subject::Share(all[at].id));
    let drawn = draw(vec![look(0)]);
    shows(
        &drawn,
        &["Paddington 2 (2017)", "Long evenings", "Quiet Owl"],
    );
    shows(
        &drawn,
        &["Blue Fox, 19:10, 4.2 GB", "Free the place", "End it"],
    );
    offers_none(&drawn, &["Let it in"]);
    let drawn = draw(vec![look(1)]);
    shows(&drawn, &["271 828", "Refuse", "Let it in"]);
    let drawn = draw(vec![look(2)]);
    shows(&drawn, &["It cannot go on", "Invite again"]);
    offers_none(&drawn, &["End it", "Change"]);

    // What is there already is in the form, and an invitation is seen once.
    let form = draw(vec![look(0), Message::WriteShare(Some(all[0].id))]);
    shows(&form, &["value=\"2027-01-31\"", "Left out"]);
    shows(&form, &["For the children", "Whole libraries"]);
    let write = |blank, text: &str| {
        Message::EditShare(share::Edit::Text(blank, text.into()))
    };
    let library = libraries().all[1].id;
    let made = draw(vec![
        Message::WriteShare(None),
        write(share::Blank::Name, "Dana"),
        write(share::Blank::OwnName, "Attic"),
        Message::EditShare(share::Edit::Library(library, true)),
        Message::SaveShare,
    ]);
    shows(
        &made,
        &["ferrex://share/v1/", "nobody can see it here again"],
    );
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
        Message::Open(Page::Review),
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
        sample::{marker_library, reported_marker_file},
    };
    let edit = Message::MarkerReview;
    let file = vec![
        Message::Open(Page::Review),
        edit(Action::Open(marker_library().library_id)),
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
