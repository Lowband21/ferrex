//! Files whose match is missing or doubtful, and titles of sources that
//! nobody can be sure about, beside the titles they could be.

mod albums;
mod markers;

use super::Parts;
use crate::{
    bench::Bench,
    controls::{
        Field, action, bar, choice, empty, footer, loading, nothing_yet,
        picture, sign, statement,
    },
    seam::{Line, Seam, companion, list, pixels},
};
use dioxus::prelude::*;
use ferrex_console::{
    desk::{Message, Stack},
    page::Page,
    review::{
        Candidate, Case, Fits, Group, Item, Line as Row, NOTHING, Verdict,
    },
};
use uuid::Uuid;

const LIST: Seam = list("review.list");
const DETAILS: Seam = companion("review.details");
/// Five groups below their heading.
const GROUPS: Seam = pixels("review.groups", 225.0, 81.0, 420.0);
/// The same with that of sources.
const WITH_SOURCES: Seam = pixels("review.groups", 260.0, 81.0, 420.0);
/// The names of what is compared, and the least that a title needs.
const NAMES: usize = 122;
const TITLE: usize = 150;
/// How wide they get where there is more room than that.
const WIDEST: usize = 320;

pub(super) fn playback_markers(bench: Bench) -> Parts {
    let desk = bench.desk.read();
    if desk.console.waiting_for_libraries() {
        return Parts::waiting();
    }
    if let Some((title, words, label, open)) = desk.marker_setup() {
        let go = action(label).on_press(open).view(bench);
        return Parts::new(nothing_yet("film", title, words, go));
    }
    markers::view(bench)
}

pub fn view(bench: Bench) -> Parts {
    let desk = bench.desk.read();
    let review = &desk.console.review;
    if review.managing_history() {
        return Parts::new(rsx! {div{class:"scroll",{progress_review(bench)}}});
    }
    if review.albums.library().is_some() {
        return albums::view(bench);
    }
    if review.local.visible() {
        return local_review(bench);
    }
    let Some(known) = review.known() else {
        let Some(why) = review.trouble() else {
            return Parts::waiting();
        };
        let again = action("Try again").on_press(Message::Open(Page::Review));
        return Parts::new(rsx! {
            div { class: "empty",
                {sign("triangle-alert")}
                h3 { "The list cannot be shown" }
                p { "{why}." }
                {again.view(bench)}
            }
        });
    };
    let groups = desk.stacks();
    let seam = if groups.len() > 5 {
        WITH_SOURCES
    } else {
        GROUPS
    };
    let height = bench.panes.read().length(seam);
    let groups = groups.into_iter().map(|one| group(bench, one));
    let related = review
        .related_label()
        .filter(|_| desk.may(&Message::PickRelated))
        .map(|label| {
            action(label)
                .id("review-related")
                .on_press(Message::PickRelated)
                .view(bench)
        });
    let releases=review.releases().iter().map(|r|{
        let id=r.library;
        let name=r.label();
        let open=desk.review_row(r);
        rsx!{button{key:"{id}",r#type:"button",onclick:move |_|bench.act(open.clone()),
            span{"{name}"}
        }}
    });
    let files = known.items.iter().map(|item| file(bench, item));
    let older = known.next.is_some().then(|| {
        let older = action("Show older ones").busy(review.is_waiting());
        footer(bench, [older.on_press(Message::OlderReview)])
    });
    let list = rsx! {
        div { class: "groups", height: "{height}",
            {bar("Review", &desk.waits_in_review(), vec![])}
            div { class: "scroll", {groups} }
        }
        Line { seam, down: true }
        {libraries(bench)}
        {related}
        div { class: "scroll", {releases} {files} {older} }
    };
    let details = review.case().map(|case| details(bench, case));
    Parts::new(middle(bench))
        .list(LIST, list)
        .details(DETAILS, details)
}

fn group(bench: Bench, one: Stack) -> Element {
    let open = one.open;
    rsx! {
        button {
            key: "{one.name}",
            r#type: "button",
            class: if one.on { "selected" },
            "aria-pressed": "{one.on}",
            onclick: move |_| bench.act(open.clone()),
            span { "{one.name}" }
            b { class: if one.warns { "warn" }, "{one.count}" }
        }
    }
}

/// Shows the titles of one source alone, if several have some.
fn sources(bench: Bench) -> Option<Element> {
    let desk = bench.desk.read();
    let all = desk.waiting_sources();
    if all.is_empty() {
        return None;
    }
    let value = |id: Option<Uuid>| id.map(|id| id.to_string());
    let of = value(desk.console.review.source()).unwrap_or_default();
    let all = all.into_iter();
    let all = all.map(|(id, name)| (value(id).unwrap_or_default(), name));
    let choice = choice("Source", all, &of, false, move |id| {
        let id = Uuid::parse_str(&id).ok();
        bench.act(Message::Unclear(id, None));
    });
    Some(rsx! { div { class: "filters", {choice} } })
}

/// Shows one library alone, if there are several.
fn libraries(bench: Bench) -> Option<Element> {
    let desk = bench.desk.read();
    if desk.console.review.is_of_sources() {
        return sources(bench);
    }
    let Some(directory) = desk.console.libraries.as_ref() else {
        return desk.console.review.local.visible().then(|| {
            action("All libraries")
                .on_press(Message::ReviewLibrary(None))
                .view(bench)
        });
    };
    let all = &directory.all;
    if all.len() < 2
        && !all.iter().any(|library| {
            library.anime == Some(true)
                || matches!(
                    library.kind,
                    ferrex_console::libraries::Kind::Music
                        | ferrex_console::libraries::Kind::Anime
                )
        })
    {
        return None;
    }
    let every = (String::new(), "All libraries".to_owned());
    let names = all.iter().map(|one| (one.id.to_string(), one.name.clone()));
    let of = desk.console.review.library();
    let links = Message::ReviewProgress(
        ferrex_console::review::progress::Action::Links,
    );
    let visible = all.iter().any(|l| {
        Some(l.id) == of
            && l.on
            && (l.anime == Some(true)
                || l.kind == ferrex_console::libraries::Kind::Anime)
    });
    let browse = (visible && desk.may(&links))
        .then(|| action("Linked histories").on_press(links).view(bench));
    let of = of.map(|id| id.to_string()).unwrap_or_default();
    let names = std::iter::once(every).chain(names);
    let choice = choice("Library", names, &of, false, move |id| {
        let id = Uuid::parse_str(&id).ok();
        bench.act(Message::ReviewLibrary(id));
    });
    Some(rsx! { div { class: "filters", {choice} {browse} } })
}

/// One file or series, with a box to decide about several together.
fn file(bench: Bench, item: &Item) -> Element {
    let desk = bench.desk.read();
    let on = desk.console.review.is_picked(&item.id);
    let why = match desk.console.review.warns(item) {
        true => "warn",
        false => "dim",
    };
    let (pick, also) = (item.id.clone(), Message::Also(item.id.clone()));
    let ticks = desk.may(&also);
    rsx! {
        div {
            key: "{item.id}",
            class: "file",
            class: if on { "selected" },
            button {
                r#type: "button",
                "aria-pressed": "{on}",
                onclick: move |_| bench.act(Message::Pick(pick.clone())),
                span { class: "thumb tall", {picture(item.poster.as_deref())} }
                span { class: "words",
                    b { "{item.name}" }
                    span { class: "{why}", "{item.why}" }
                }
            }
            if ticks {
                button {
                    class: "tick",
                    r#type: "button",
                    role: "checkbox",
                    title: "Decide about several together",
                    "aria-label": "Also {item.name}",
                    "aria-checked": "{on}",
                    onclick: move |_| bench.act(also.clone()),
                    i { if on { {sign("check")} } }
                }
            }
        }
    }
}

fn middle(bench: Bench) -> Element {
    let desk = bench.desk.read();
    let review = &desk.console.review;
    let picked = review.picked().count();
    let page = match review.case() {
        Some(case) => compared(bench, case),
        None if picked > 1 => together(bench, picked),
        None => match review.trouble() {
            Some(why) => empty(
                "triangle-alert",
                "This cannot be shown",
                &format!("{why}."),
            ),
            None if picked == 1 || review.is_asking() => {
                loading("Asking the server")
            }
            None => {
                let (title, words) = review.empty_message();
                empty("list-checks", title, words)
            }
        },
    };
    rsx! { {page} {buttons(bench)} }
}

/// The bar at the bottom, whose last button does what helps the most.
fn buttons(bench: Bench) -> Option<Element> {
    let desk = bench.desk.read();
    let review = &desk.console.review;
    let busy = review.is_deciding();
    let others = review.others().into_iter().map(|(word, verdict)| {
        action(word).off(busy).on_press(Message::Decide(verdict))
    });
    let lead = review.lead().map(|(word, verdict)| {
        action(word)
            .lead()
            .busy(busy)
            .on_press(Message::Decide(verdict))
    });
    let all: Vec<_> = others.chain(lead).collect();
    if all.is_empty() || !desk.may(&Message::Decide(Verdict::Ignore)) {
        return None;
    }
    let words = review.note();
    let all = all.into_iter().map(|one| one.view(bench));
    Some(rsx! {
        div { class: "changes decision", div { p { "{words}" } } {all} }
    })
}

/// What there is, and the titles it could be, side by side.
fn compared(bench: Bench, case: &Case) -> Element {
    let desk = bench.desk.read();
    let review = &desk.console.review;
    let titles = review.titles();
    // What is damaged or without its artwork has the right title already.
    let asks = case.item.local_episode_of.is_none()
        && !case
            .local_title
            .as_ref()
            .is_some_and(|local| local.tmdb.is_some())
        && !matches!(case.item.group, Group::Unreadable | Group::Details)
        && desk.may(&Message::FindTitle);
    let least = NAMES + TITLE * (titles.len() + 1);
    let most = NAMES + WIDEST * (titles.len() + 1);
    let heads = titles.iter().map(|title| head(bench, title));
    let lines = review.lines(titles.iter());
    let lines = lines.iter().map(|one| line(bench, one, titles));
    let (file, side) = (&case.file, review.side());
    let cover = match review.is_of_sources() {
        true => art(case.item.poster.as_deref()),
        false => sign("square-play"),
    };
    let place = file.holds.as_deref().unwrap_or(&file.place);
    let none = review.is_searched() && titles.is_empty();
    let (words, busy) = (review.find(), review.is_searching());
    let (typed, find) = (Message::TypeTitle, Message::FindTitle);
    let search = another(bench, ANOTHER, words, busy, typed, find);
    rsx! {
        {statement(&case.item.why, case.hint.as_deref(), None)}
        div { class: "scroll compared",
            div { class: "across",
                table { min_width: "{least}px", max_width: "{most}px",
                    thead {
                        tr {
                            td {}
                            th { scope: "col",
                                span { class: "poster", {cover} }
                                b { "{side}" }
                                span { class: "soft", title: "{file.name}",
                                    "{file.name}"
                                }
                                span { class: "dim", "{place}" }
                            }
                            {heads}
                        }
                    }
                    tbody { {lines} }
                }
            }
            if asks {
                {search}
                if none { {empty("search", NOTHING.0, NOTHING.1)} }
            }
            div { class: "inline",
                {explained(bench, case)}
                {asides(bench, case)}
            }
        }
    }
}

/// One thing that both sides say something about.
fn line(bench: Bench, one: &Row, titles: &[Candidate]) -> Element {
    let (file, known) = &one.file;
    let said = one.titles.iter().zip(titles).map(|((words, fits), title)| {
        let (name, ink) = match fits {
            Some(Fits::Same) => (Some("check"), "same"),
            Some(Fits::Close) => (Some("check"), "close"),
            Some(Fits::Different) => (Some("x"), "warn"),
            Some(Fits::Unknown) => (None, "dim"),
            // There is nothing to compare, only to read.
            None => (None, ""),
        };
        let tmdb = title.tmdb;
        rsx! {
            td {
                key: "{tmdb}",
                class: if is_chosen(bench, tmdb) { "chosen" },
                onclick: move |_| bench.act(Message::ChooseTitle(tmdb)),
                span { class: "{ink}",
                    if let Some(name) = name { {sign(name)} }
                    "{words}"
                }
            }
        }
    });
    rsx! {
        tr { key: "{one.name}", class: if one.is_long { "told" },
            th { scope: "row", "{one.name}" }
            td { class: if !known { "dim" }, "{file}" }
            {said}
        }
    }
}

/// A poster, or a word about there being none.
fn art(address: Option<&str>) -> Element {
    match address {
        Some(address) => picture(Some(address)),
        None => rsx! { "No artwork" },
    }
}

fn is_chosen(bench: Bench, tmdb: u64) -> bool {
    let desk = bench.desk.read();
    desk.console
        .review
        .chosen()
        .is_some_and(|one| one.tmdb == tmdb)
}

/// The name and the poster of a title. Whoever presses it sees what it would
/// change to take it.
fn head(bench: Bench, title: &Candidate) -> Element {
    let (tmdb, on) = (title.tmdb, is_chosen(bench, title.tmdb));
    let by = title.by.as_deref().unwrap_or_default();
    rsx! {
        th { key: "{tmdb}", scope: "col", class: if on { "chosen" },
            button {
                r#type: "button",
                "aria-pressed": "{on}",
                onclick: move |_| bench.act(Message::ChooseTitle(tmdb)),
                span { class: "poster", {art(title.poster.as_deref())} }
                b { "{title.title}" }
                span { class: "soft", "{title.when()}" }
                span { class: "dim", "{by}" }
            }
        }
    }
}

/// What the search for another title is called, and what it takes.
const ANOTHER: (&str, &str) = ("Another title", "Title, year or a TMDB link");

/// A search for a title. `typed` and `find` say what happens with the words.
fn another(
    bench: Bench,
    (name, takes): (&str, &str),
    words: &str,
    busy: bool,
    typed: fn(String) -> Message,
    find: Message,
) -> Element {
    let field = Field {
        id: "another-title".into(),
        name: name.into(),
        text: words.to_owned(),
        placeholder: takes.into(),
        sign: Some("search"),
        ..Field::default()
    };
    let submit = find.clone();
    let submit = Box::new(move || bench.act(submit.clone()));
    let typed = move |text| bench.act(typed(text));
    let field = field.view(typed, Some(submit), None);
    let none = words.trim().is_empty();
    let find = action("Search").busy(busy).off(none).on_press(find);
    rsx! {
        div { class: "another",
            span { class: "dim", "{name}" }
            {field}
            {find.view(bench)}
        }
    }
}

/// Several of them, which somebody decides about together.
fn together(bench: Bench, picked: usize) -> Element {
    let desk = bench.desk.read();
    let rows = desk.console.review.picked().map(|item| {
        let best = match &item.best {
            Some(best) => format!("Fits best: {best}"),
            None if item.local_version.is_some() => {
                "Review before publishing".into()
            }
            None if item.is_short => "Short enough for a trailer".into(),
            None => "Nothing fits well".into(),
        };
        let out = action("Leave out").quiet().only_sign("x");
        let out = out.on_press(Message::Also(item.id.clone()));
        rsx! {
            div { key: "{item.id}", class: "entry",
                span { class: "thumb tall", {picture(item.poster.as_deref())} }
                span { class: "words",
                    b { "{item.name}" }
                    span { class: "dim", "{item.why}" }
                }
                span { class: "words", span { class: "soft", "{best}" } }
                {out.view(bench)}
            }
        }
    });
    let words = "What you decide goes for all of them";
    let what = match desk.console.review.is_of_sources() {
        true => "titles",
        false => "files",
    };
    rsx! {
        {statement(&format!("{picked} {what}"), Some(words), None)}
        div { class: "scroll together", {rows} }
    }
}

/// Why it is here, what a choice changes, and how to avoid the question.
fn details(bench: Bench, case: &Case) -> Element {
    let desk = bench.desk.read();
    let head = match desk.console.review.chosen() {
        Some(title) => rsx! {
            div { class: "still",
                {picture(title.backdrop.as_deref())}
                h2 { "{title.title}" }
                p { "{desk.console.review.about(title)}" }
            }
        },
        None => bar(&case.item.name, "", vec![]),
    };
    rsx! {
        div { class: "scroll", {head} {explained(bench, case)} }
        {asides(bench, case)}
    }
}

/// Everything there is to say about it, part by part.
fn explained(bench: Bench, case: &Case) -> Element {
    let desk = bench.desk.read();
    let review = &desk.console.review;
    let parts = review.says();
    let parts = parts
        .iter()
        .map(|one| part(bench, one.name, &one.words, one.code.as_deref()));
    let place = (!review.is_of_sources())
        .then(|| part(bench, "Where it is", "", Some(&case.file.path)));
    rsx! {
        {parts}
        {progress_review(bench)}
        {place}
    }
}

/// What does not decide anything.
fn asides(bench: Bench, case: &Case) -> Element {
    let desk = bench.desk.read();
    let review = &desk.console.review;
    let source = desk.opens_source();
    let source = source.map(|(name, open)| action(name).on_press(open));
    let check =
        case.shoko
            .filter(|_| desk.may(&Message::CompareShoko))
            .map(|_| {
                action("Check Shoko")
                    .busy(review.is_comparing())
                    .on_press(Message::CompareShoko)
            });
    let again = case.can.contains(&Verdict::LookAgain).then(|| {
        let again = action("Look again").busy(review.is_deciding());
        again.on_press(Message::Decide(Verdict::LookAgain))
    });
    let copy = (!review.is_of_sources()).then(|| {
        let copy = Message::Copy(case.file.path.clone());
        action("Copy the path").on_press(copy)
    });
    footer(bench, [source, check, again, copy].into_iter().flatten())
}

/// A heading with some words, and perhaps a name to take over as it is.
fn part(bench: Bench, name: &str, words: &str, code: Option<&str>) -> Element {
    let code = code.map(|code| {
        let copy = action("Copy").only_sign("copy");
        let copy = copy.on_press(Message::Copy(code.to_owned()));
        rsx! { div { class: "taken", pre { "{code}" } {copy.view(bench)} } }
    });
    rsx! {
        section { class: "why",
            h3 { "{name}" }
            if !words.is_empty() { p { "{words}" } }
            {code}
        }
    }
}

fn local_review(bench: Bench) -> Parts {
    use ferrex_console::review::local::Action;
    let desk = bench.desk.read();
    let form = &desk.console.review.local;
    let edit = Message::LocalReview;
    let find = Field {
        id: "review-local-query".into(),
        name: "Find local files".into(),
        text: form.query.clone(),
        placeholder: (if form.repairing {
            "File path"
        } else {
            "File, title or credit"
        })
        .into(),
        ..Field::default()
    }
    .view(
        move |value| bench.act(Message::LocalReview(Action::Query(value))),
        Some(Box::new(move || {
            bench.act(Message::LocalReview(Action::Find))
        })),
        None,
    );
    let filters = footer(
        bench,
        [
            action("Find")
                .busy(form.busy())
                .on_press(edit(Action::Find)),
            action(if form.edited {
                "All files"
            } else {
                "Edited only"
            })
            .on_press(edit(Action::Edited)),
        ]
        .into_iter()
        .chain((!form.repairing && !form.moving).then(|| {
            action(if form.count() == form.rows().len() {
                "Clear"
            } else {
                "Select page"
            })
            .on_press(edit(Action::All))
        })),
    );
    let files = form.rows().iter().map(|entry| {
        let id = entry.target.id;
        let selected = form.picked(id);
        rsx! {
            button { key:"{id}", r#type:"button", class:if selected { "selected" },
                "aria-pressed":"{selected}",onclick:move |_| bench.act(Message::LocalReview(Action::Select(id))),
                span { "{entry.current}" }
                small { class:"dim",
                    if entry.retain_audio==Some(true) { "Confirmed · " }
                    if entry.retain_audio==Some(false) { "Changed file · " }
                    if let Some(reason)=form.automatic_label(entry) { "{reason} · " }
                        else if entry.corrected { "Edited · " }
                    if let Some((why,_))=form.hold(entry) { "{why} · " }
                    "{entry.filename}"
                }
            }
        }
    });
    let list = rsx! {
        {libraries(bench)}
        div { class:"filters", {find} }
        {filters}
        if let Some(open)=desk.console.review.library().and_then(|id|desk.album_matches(id)){
            {action("Album matches").id("review-album-open").on_press(open).view(bench)}
        }
        if form.show_moves(){
            {action(if form.moving {"All files"}else{"Possible moves"}).busy(form.busy()).on_press(edit(Action::Moves)).view(bench)}
        }
        if !form.music {
            div {class:"filters",
                    {action(if form.awaiting {"All releases"}else{"Awaiting review"}).busy(form.busy()).on_press(edit(Action::Awaiting)).view(bench)}
                    if form.show_repairs(){
                        {action(if form.repairing {"All releases"}else{"Needs repair"}).busy(form.busy()).on_press(edit(Action::Repairs)).view(bench)}
                    }
                    if form.automatic_filter(){
                        {action(if form.automatic {"All releases"}else{"Automatic only"}).busy(form.busy()).on_press(edit(Action::Automatic)).view(bench)}
                    }
                }
        }
        div { class:"scroll groups", {files}
            if form.more() { {action("Next page").on_press(edit(Action::Next)).view(bench)} }
        }
    };
    let heading = if form.moving {
        "Possible recording moves".to_owned()
    } else if form.repairing {
        "Needs repair".to_owned()
    } else {
        format!("{} selected", form.count())
    };
    let controls = if form.moving {
        let moves=form.move_cards().map(|card|{
            let earlier=card.choices.into_iter().map(|(label,choose,selected)|{
                let button=choose.map(|a|action(if selected {"Keep this history · saved"}else{"Keep this history"}).busy(form.busy()).on_press(edit(a)).view(bench));
                rsx!{div{class:"statement",p{"Earlier · {label}"}{button}}}
            });
            let separate=action(if card.separated {"Import separately · saved"}else{"Import separately"})
                .busy(form.busy()).on_press(edit(card.separate)).view(bench);
            let withdraw=card.clear.map(|a|action("Withdraw choice").busy(form.busy()).on_press(edit(a)).view(bench));
            let confirm=card.confirmation.map(|(question,accept)|rsx!{
                div{class:"statement",p{"{question}"}
                    {action("Confirm").busy(form.busy()).on_press(edit(accept)).view(bench)}
                    {action("Cancel").on_press(edit(Action::Cancel)).view(bench)}
                }
            });
            rsx!{div{class:"statement",h4{"Incoming · {card.incoming}"} p{class:"dim","{card.reason}"}
                {earlier}{separate}{withdraw}{confirm}
            }}
        });
        rsx! {p{"Each saved choice is checked again on the next full scan."}{moves}}
    } else if form.repairing {
        let repairs=form.repair_rows().map(|(name,why,help)|rsx!{
            div{class:"statement",h4{"{name}"} p{"{why}"} p{class:"dim","{help}"}}
        });
        rsx! {p{"These files need attention before Ferrex can match them."}{repairs}}
    } else if let Some(rows) = form.comparison() {
        let changes = rows.iter().map(|row| {
            let after = row.proposed.as_deref().unwrap_or_default();
            rsx! { div { class:"statement",
                h4 { "{row.filename}" }
                p { class:"dim", "Current · {row.current}" }
                p { "Proposed · {after}" }
            } }
        });
        let apply = footer(
            bench,
            [
                action("Back to editing").on_press(edit(Action::Cancel)),
                action(form.apply_label())
                    .lead()
                    .busy(form.busy())
                    .on_press(edit(Action::Apply)),
            ],
        );
        rsx! { {changes} {apply} }
    } else if form.count() > 0 {
        let selected = form.rows().iter().filter(|r| form.picked(r.target.id));
        let undo = selected.clone().all(|r| r.undo);
        let selected = selected.take(3).map(|row| {
            rsx! {
                div { class:"statement",
                    h4 { "{row.filename}" }
                    if let Some((_,hint))=form.hold(row) { p { "{hint}" } }
                    if let Some(reason)=form.automatic_label(row) { p { "{reason}" } }
                    p { class:"dim", "Scanned · {row.scanned}" }
                    if row.corrected { p { "Current · {row.current}" } }
                }
            }
        });
        let tmdb = form.tmdb_enabled().then(|| {
            let title=Field {
                id:"local-tmdb".into(), name:"TMDB title or ID".into(), text:form.tmdb_title.clone(),
                placeholder:"Title (year), tv/123 or movie/123".into(), ..Field::default()
            }.view(move |v| bench.act(Message::LocalReview(Action::TmdbTitle(v))),None,None);
            let group=Field {
                id:"local-tmdb-group".into(), name:"Episode group ID (optional)".into(),text:form.episode_group.clone(),
                placeholder:"Use regular season numbers".into(), ..Field::default()
            }.view(move |v| bench.act(Message::LocalReview(Action::EpisodeGroup(v))),None,None);
            let browse=action(form.browse_label()).off(!form.can_browse())
                .busy(form.busy()).on_press(edit(Action::BrowseTmdb)).view(bench);
            let choices=form.choices.iter().enumerate().map(|(index,result)|{
                let choose=action("Use").on_press(edit(Action::UseTmdb(index))).view(bench);
                let label=result.label.clone();
                rsx!{ div{class:"another", {choose} span{"{label}"} } }
            });
            let check=action("Check TMDB").off(form.tmdb_title.trim().is_empty())
                .busy(form.busy()).on_press(edit(Action::CheckTmdb)).view(bench);
            rsx! {
                p { class:"dim", "TMDB receives the title or ID you enter. Select one film or episodes of the same series." }
                div { class:"another", span { class:"dim", "TMDB title or ID" } {title} }
                {browse}
                {choices}
                div { class:"another", span { class:"dim", "Episode group ID (optional)" } {group} }
                {check}
            }
        });
        let fields = form.form().map(|(key,value)| {
            let name = key.label(form.music);
            let input = Field {
                id:format!("local-{key:?}"), name:name.to_owned(), text:value.to_string(),
                placeholder:"Keep current".into(), ..Field::default()
            }.view(move |text| bench.act(Message::LocalReview(Action::Edit(key,text))),None,None);
            rsx! { div { class:"another", span { class:"dim", "{name}" } {input} } }
        });
        let compare = footer(
            bench,
            [
                action(form.preview_label())
                    .lead()
                    .busy(form.busy())
                    .on_press(edit(Action::Preview)),
                action("Preview undo")
                    .off(!undo)
                    .on_press(edit(Action::Undo)),
                action("Restore scanned tags")
                    .off(form.publishing())
                    .on_press(edit(Action::Reset)),
            ],
        );
        let confirmation = form.retag_label().map(|name| {
            footer(
                bench,
                [action(name).busy(form.busy()).on_press(edit(Action::Retag))],
            )
        });
        let lookup = form.lookup().map(|name| {
            footer(
                bench,
                [action(name)
                    .busy(form.busy())
                    .on_press(edit(Action::Lookup))],
            )
        });
        let scenes =
            (!form.music && (3..=6).contains(&form.count())).then(|| {
                footer(
                    bench,
                    [action("Find openings and endings")
                        .busy(form.busy())
                        .on_press(edit(Action::DetectScenes))],
                )
            });
        rsx! { {selected} {confirmation} {tmdb} {lookup} {scenes} p { "Blank fields keep their current values. Files stay unchanged." } {fields} {compare} }
    } else {
        rsx! { p { "Select one or more files to review their tags and placement." } }
    };
    Parts::new(rsx! {
        {bar("Review",&heading,vec![])}
        div { class:"scroll",
            if let Some(message) = &form.notice { p { role:"status", "{message}" } }
            {progress_review(bench)}
            {controls}
        }
    }).list(LIST,list)
}

fn progress_review(bench: Bench) -> Element {
    use ferrex_console::review::progress::Action;
    let desk = bench.desk.read();
    let send = Message::ReviewProgress;
    if !desk.may(&send(Action::Preview)) {
        return rsx! {};
    }
    let Some(dialog) = desk.console.review.progress_dialog() else {
        return rsx! {};
    };
    let note = dialog.note();
    let rows = dialog.impacts().into_iter().map(|impact| {
        let include = impact.option.map(|(name, choice)| {
            action(name).on_press(send(choice)).view(bench)
        });
        rsx! {
            div{class:"statement",
                h4{"{impact.name}"}
                p{"{impact.description}"}
                {include}
            }
        }
    });
    let buttons = dialog.actions().into_iter().map(|(name, choice)| {
        let button = action(name);
        let button = if choice == Action::Confirm {
            button.lead()
        } else {
            button
        };
        button.on_press(send(choice))
    });
    rsx! {
        section{class:"why",
            h3{"Watch history"}
            p{role:"status","{note}"}
            {rows}
            {footer(bench,buttons)}
        }
    }
}
