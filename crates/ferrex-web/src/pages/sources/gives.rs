//! What a friend may play from here and within which limits: an invitation
//! that somebody writes, and what there is in a share already.

use super::{
    ALONG, give, head, sharing, unsaved,
    wall::{Card, Wall},
};
use crate::{
    bench::Bench,
    controls::{
        Field, action, bar, counted_segments, footer, loading, picture,
        segments, sign,
    },
    pages::Parts,
};
use dioxus::prelude::*;
use ferrex_console::{
    Mood,
    clock::count,
    desk::Message,
    shares::{Share, Title},
    sharing::draft::{
        Asked, Draft, ENDS, Edit, Give, LAST_DAY, NOTHING, OWN_NAME, PEOPLE,
        PICTURE, SINGLE, STREAMS, UNTIL, WHO, chosen,
    },
    sources::rules::heading,
};

/// A new invitation, or one that is on its way and that somebody changes.
pub fn write(bench: Bench, draft: &Draft) -> Parts {
    let (title, note) = draft.title();
    let (name, id) = (blank(bench, draft, &WHO, "main"), place("main", &WHO));
    let main = rsx! {
        {head(bench, &title, (note, Mood::Quiet), None)}
        div { class: "for",
            label { r#for: "{id}", "{WHO.name}" }
            {name}
        }
        div { class: "scroll gives", "aria-busy": "{draft.sending}",
            div { class: "all", {given(bench, draft)} }
            div { class: "inline",
                {bar("Limits", "", vec![])}
                {limits(bench, draft, "inline")}
                {sum(bench, draft)}
            }
        }
        {changes(bench, draft)}
    };
    let along = rsx! {
        {bar("Limits", "", vec![])}
        div { class: "scroll", {limits(bench, draft, "aside")} }
        {sum(bench, draft)}
    };
    Parts::new(main).along(ALONG, along)
}

/// What is in a share that the other server uses already. Whoever changes
/// something begins to write it.
pub fn view(bench: Bench, one: &Share) -> Parts {
    let desk = bench.desk.read();
    let Some(draft) = desk.written() else {
        let main = rsx! {
            {sharing::top(bench, one)}
            {loading("Asking the server")}
        };
        return Parts::new(main);
    };
    let writes = desk.share.is_some();
    // Nobody can change one that has ended.
    let over = one.is_over().then_some("true");
    let main = rsx! {
        {sharing::top(bench, one)}
        div { class: "scroll gives", "aria-busy": "{draft.sending}",
            div { class: "all", "inert": over, {given(bench, &draft)} }
            if writes {
                div { class: "inline",
                    {bar("Limits", "", vec![])}
                    {limits(bench, &draft, "inline")}
                    {sum(bench, &draft)}
                }
            } else {
                {sharing::inline(bench, one)}
            }
        }
        if writes { {changes(bench, &draft)} }
    };
    let along = match writes {
        true => rsx! {
            {bar("Limits", "", vec![])}
            div { class: "scroll", {limits(bench, &draft, "aside")} }
            {sum(bench, &draft)}
        },
        false => sharing::limits(bench, one),
    };
    Parts::new(main).along(ALONG, along)
}

/// Saves what somebody has written, or forgets it.
fn changes(bench: Bench, draft: &Draft) -> Element {
    let bar = bench.desk.read().console.sharing.bar(draft);
    let cancel = action("Cancel").quiet().off(draft.sending);
    let cancel = cancel.on_press(Message::Close);
    let save = action(draft.saves()).lead().busy(draft.sending);
    let save = save.off(!bar.can_save).on_press(Message::SaveShare);
    unsaved(bench, &bar, [cancel, save])
}

/// Whole libraries, collections, single titles, and all of it together.
fn given(bench: Bench, draft: &Draft) -> Element {
    let desk = bench.desk.read();
    let sharing = &desk.console.sharing;
    let edit = move |edit| bench.act(Message::EditShare(edit));
    let libraries = sharing.to_give(draft);
    let collections = sharing.to_collect(draft);
    let singles = sharing.singles(draft);
    let found = sharing.found(draft);
    let of_libraries = chosen(&libraries);
    let of_collections = chosen(&collections);
    let libraries = libraries.into_iter().map(|one| {
        let id = one.key;
        let film = if one.series { "tv" } else { "film" };
        row(&one, sign(film), move |on| edit(Edit::Library(id, on)))
    });
    let has_collections = !collections.is_empty();
    let collections = collections.into_iter().map(|one| {
        let id = one.key;
        row(&one, sign("library"), move |on| {
            edit(Edit::Collection(id, on))
        })
    });
    let single = move |one: Give<Title>| {
        let title = one.key.clone();
        let poster = rsx! {
            span { class: "thumb tall", {picture(one.poster.as_deref())} }
        };
        row(&one, poster, move |on| {
            edit(Edit::Single(title.clone(), on))
        })
    };
    let nothing = found.as_ref().is_some_and(Vec::is_empty);
    let singles = singles.into_iter().map(single);
    let found = found.into_iter().flatten().map(single);
    rsx! {
        div { class: "picks",
            section {
                {bar("Libraries", &of_libraries, vec![])}
                {libraries}
            }
            if has_collections {
                section {
                    {bar("Collections", &of_collections, vec![])}
                    {collections}
                }
            }
            section {
                {bar("Single titles", &draft.decides(), vec![])}
                {find(bench, draft)}
                if nothing {
                    p { class: "help dim found", role: "status", "{NOTHING}" }
                }
                {found}
                {singles}
            }
        }
        if sharing.is_told() { {sees(bench, draft)} }
    }
}

fn row<K>(
    one: &Give<K>,
    picture: Element,
    turn: impl Fn(bool) + 'static,
) -> Element {
    give(&one.name, &one.note, &one.aside, picture, one.on, turn)
}

/// A search for a title to add or to leave out.
fn find(bench: Bench, draft: &Draft) -> Element {
    let field = Field {
        id: "share-find".into(),
        name: SINGLE.into(),
        text: draft.find().to_owned(),
        placeholder: SINGLE.into(),
        sign: Some("search"),
        ..Field::default()
    };
    let typed = move |text| bench.act(Message::EditShare(Edit::Find(text)));
    let submit = Box::new(move || bench.act(Message::FindToShare));
    let field = field.view(typed, Some(submit), None);
    let search = (!draft.find().trim().is_empty()).then(|| {
        let search = action("Search").busy(draft.is_searching());
        search.on_press(Message::FindToShare).view(bench)
    });
    rsx! { div { class: "find", {field} {search} } }
}

/// All that the other side gets to see.
fn sees(bench: Bench, draft: &Draft) -> Element {
    let desk = bench.desk.read();
    let sharing = &desk.console.sharing;
    let kinds = sharing.sees().map(|(films, series)| {
        let kinds = [(false, films), (true, series)].map(|(kind, some)| {
            let some = count(some.unsigned_abs());
            (kind, heading(kind).to_owned(), Some(some))
        });
        counted_segments(kinds, &sharing.series, false, move |series| {
            bench.act(Message::ShowSeries(series));
        })
    });
    let cards: Vec<_> = sharing.titles().iter().map(Card::of).collect();
    let more = sharing.has_more().then(|| {
        footer(bench, [action("Show more").on_press(Message::MoreToShare)])
    });
    rsx! {
        section { class: "sees",
            {bar(&draft.sees(), "", kinds.into_iter().collect())}
            Wall { look: "", cards }
            {more}
        }
    }
}

/// How much of it, for how many, and until when.
fn limits(bench: Bench, draft: &Draft, part: &str) -> Element {
    let edit = move |edit| bench.act(Message::EditShare(edit));
    let off = draft.sending;
    let heights = draft.heights();
    let heights = segments(heights, &draft.height(), off, move |height| {
        edit(Edit::Height(height));
    });
    let ends = ENDS.map(|(ends, name)| (ends, name.to_owned()));
    let ends = segments(ends, &draft.ends(), off, move |ends| {
        edit(Edit::Ends(ends));
    });
    let asked = |one: &Asked| {
        let field = blank(bench, draft, one, part);
        rsx! {
            {field}
            if !one.help.is_empty() { p { class: "help", "{one.help}" } }
        }
    };
    rsx! {
        div { class: "form",
            h3 { "{STREAMS.name}" }
            {asked(&STREAMS)}
            h3 { "{PEOPLE.name}" }
            {asked(&PEOPLE)}
            h3 { "{PICTURE}" }
            {heights}
            h3 { "{UNTIL}" }
            {ends}
            if draft.ends() { {asked(&LAST_DAY)} }
            if draft.is_new() {
                h3 { "{OWN_NAME.name}" }
                {asked(&OWN_NAME)}
            }
        }
    }
}

/// The name of a field for the keyboard. Some of them are there twice, of
/// which only one is to be seen.
fn place(part: &str, one: &Asked) -> String {
    format!("{part}-{}", one.blank.id())
}

fn blank(bench: Bench, draft: &Draft, one: &Asked, part: &str) -> Element {
    let blank = one.blank;
    let field = Field {
        id: place(part, one),
        name: one.name.into(),
        text: draft.text(blank).into(),
        placeholder: one.example.into(),
        unit: one.unit.into(),
        locked: draft.sending,
        numeric: blank.is_number(),
        sign: (blank == WHO.blank).then_some("user"),
        ..Field::default()
    };
    let steps = blank.is_number().then(|| {
        let [less, more] = [-1, 1].map(|by| draft.step(blank, by));
        let step = move |by| {
            let one = if by > 0 { &more } else { &less };
            bench.act(Message::EditShare(one.clone()));
        };
        Box::new(step) as Box<dyn Fn(i32)>
    });
    let typed =
        move |text| bench.act(Message::EditShare(Edit::Text(blank, text)));
    let save = Box::new(move || bench.act(Message::SaveShare));
    field.view(typed, Some(save), steps)
}

/// What comes of all that, as soon as the server has added it up.
fn sum(bench: Bench, draft: &Draft) -> Element {
    let sum = bench.desk.read().console.sharing.sum(draft);
    rsx! {
        div { class: "sum", role: "status",
            if let Some((title, words)) = sum {
                b { "{title}" }
                p { "{words}" }
            }
        }
    }
}
