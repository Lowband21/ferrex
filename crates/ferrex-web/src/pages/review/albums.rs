//! Browser presentation of the same album decisions as the desktop console.
use super::*;
use ferrex_console::review::albums::{
    Input, compare, credit, guidance, status,
};

fn button(bench: Bench, word: &'static str, input: Input) -> Element {
    action(word)
        .off(bench.desk.read().console.review.albums.busy())
        .on_press(Message::AlbumReview(input))
        .view(bench)
}

pub(super) fn view(bench: Bench) -> Parts {
    let desk = bench.desk.read();
    let form = &desk.console.review.albums;
    let probe = desk.console.access.is_administrator()
        && form
            .library()
            .and_then(|id| desk.console.libraries.as_ref()?.library(id))
            .is_some_and(|library| {
                library.on && library.music_lookup == Some(true)
            });
    let status_link = form.library().and_then(|id| {
        desk.console.libraries.as_ref()?.progress(id)?;
        let open = Message::Look(ferrex_console::desk::Subject::Library(id));
        desk.may(&open).then(|| {
            action("Library status")
                .off(form.busy())
                .on_press(open)
                .view(bench)
        })
    });
    let name = form
        .library()
        .and_then(|id| desk.console.libraries.as_ref()?.library(id))
        .map_or("Music", |l| l.name.as_str());
    let scope = if form.decided() {
        "Decided"
    } else {
        "Awaiting review"
    };
    let toggle = if form.decided() {
        "Awaiting review"
    } else {
        "Decided"
    };
    let back = footer(
        bench,
        [
            action("All libraries").on_press(Message::ReviewLibrary(None)),
            action("Local files")
                .on_press(Message::ReviewLibrary(form.library())),
        ],
    );
    let rows=form.rows().iter().map(|a|{
        let id=a.album;
        let selected=form.album().is_some_and(|opened|opened.album==id);
        rsx!{
            div { key:"{id}", class:"file",class:if selected {"selected"},
                button {r#type:"button","aria-pressed":"{selected}",
                    onclick: move |_|bench.act(Message::AlbumReview(Input::Album(id))),
                    span {class:"words",
                        b {"{a.title}"}
                        span {class:"dim","{a.artist}"}
                    }
                }
            }
        }
    });
    let query = Field {
        id: "album-query".into(),
        name: "Find reviewed albums".into(),
        text: form.query.clone(),
        locked: form.busy(),
        placeholder: "Album or artist".into(),
        ..Default::default()
    }
    .view(
        move |text| bench.act(Message::AlbumReview(Input::Query(text))),
        Some(Box::new(move || {
            bench.act(Message::AlbumReview(Input::Find))
        })),
        None,
    );
    let filters = form.filters();
    let busy = form.busy();
    let list = rsx! {
        {back}
        {bar(name, scope, vec![button(bench,toggle,Input::Decided(!form.decided()))])}
        div {class:"filters", {query} {button(bench,"Find",Input::Find)}
            if form.filtered(){ {button(bench,"Clear",Input::Clear)} }
        }
        if !filters.is_empty() {
            div {class:"filters",
                for (name,active,input) in filters {
                    button {
                        key:"{name}", r#type:"button", disabled:busy,
                        class: if active {"selected"}, "aria-pressed":"{active}",
                        onclick:move |_|bench.act(Message::AlbumReview(input.clone())),
                        "{name}"
                    }
                }
            }
        }
        div {class:"scroll",
            {rows}
            if form.back() || form.more(){
                div {class:"filters",
                    if form.back(){ {button(bench,"Previous",Input::Previous)} }
                    if form.more(){ {button(bench,"Next page",Input::Next)} }
                }
            }
        }
    };
    let state = if form.busy() { "Updating…" } else { "" };
    let header = bar(
        "Album matches",
        state,
        vec![button(bench, "Reload", Input::Reload)],
    );
    let content = if form.empty() {
        let empty = if form.back() {
            "No further albums. Return to the previous page."
        } else if form.restricted() {
            "No albums match these filters. Select an active filter to clear it."
        } else if form.filtered() {
            "No matching albums here. Check the spelling or clear the search."
        } else if form.decided() {
            "No album decisions yet."
        } else {
            "No albums waiting for review."
        };
        rsx! {p{class:"summary dim","{empty}"}}
    } else if let Some(a) = form.album() {
        let album = a.album;
        let facts = credit(&a.artist, &a.edition, a.tracks.len());
        let reason = status(a);
        let current = form.candidate();
        let options = if let Some((choice, prompt)) = form.confirmation() {
            let confirm = action("Confirm")
                .id("review-album-confirm")
                .lead()
                .on_press(Message::AlbumReview(Input::Confirm(choice.clone())))
                .view(bench);
            rsx! {
                section {class:"album-evidence",role:"group","aria-label":"Confirm change",
                    p{"{prompt}"}
                    div{class:"album-actions",
                        {button(bench,"Cancel",Input::Cancel)}
                        {confirm}
                    }
                }
            }
        } else {
            let editions=a.candidates.iter().map(|c|{
                let id=c.id;
                let selected=current.is_some_and(|item|item.id==id);
                let details=credit(&c.artist,&c.edition,c.tracks.len());
                rsx!{
                    button{key:"{id}",r#type:"button",class:"album-edition","aria-pressed":"{selected}",
                        onclick:move |_|bench.act(Message::AlbumReview(Input::Edition(album,id))),
                        b{ if a.chosen==Some(id) {"Applied · "} "{c.title}" }
                        span{class:"dim","{details}"}
                    }
                }
            });
            let actions = form.actions().into_iter().map(|(word, change)| {
                button(bench, word, Input::Propose(change))
            });
            rsx! {
                section{class:"album-evidence",
                    h3 {"MusicBrainz editions"}
                    {editions}
                    if let Some(c)=current{
                        p {class:"dim","{c.id}"}
                        for difference in &c.differences {p{"{difference}"}}
                    }
                    if !form.lookup_disabled(){if let Some(hint)=guidance(a,current){ p{class:"warn","{hint}"} }}
                    div{class:"album-actions",{actions}}
                }
            }
        };
        let pairs=compare(a,current).into_iter().enumerate().map(|(index,pair)|{
            rsx!{
                tr{key:"{index}",
                    th{scope:"row","{pair.number}"}
                    td{"{pair.local}"}
                    if current.is_some(){
                        td{class:if pair.differs{"chosen"},"{pair.provider}"}
                    }
                }
            }
        });
        rsx! {
            section{class:"album-evidence",
                h3{"{a.title}"}
                p{class:"dim","{facts}"}
                p{"{reason}"}
            }
            {options}
            div{class:"across album-tracks",
                table {
                    thead{tr{
                        th{scope:"col","Disc · Track"}
                        th{scope:"col","Local tracks"}
                        if current.is_some(){th{scope:"col","MusicBrainz"}}
                    }}
                    tbody{{pairs}}
                }
            }
        }
    } else {
        rsx! {}
    };
    let pane_key = form.pane_key();
    let comparison = rsx! {
        div{key:"{pane_key}",class:"scroll compared",
            if probe {
                div {class:"album-actions",
                    {button(bench,"Check MusicBrainz",Input::Probe)}
                    {status_link}
                    span {class:"dim","Uses one public release. No library data is sent."}
                }
            }
            if let Some(message)=form.lookup_notice(){p{class:"summary",role:"status","{message}"}}
            if let Some(message)=&form.notice{p{class:"summary",role:"status","{message}"}}
            {content}
        }
    };
    Parts::new(rsx! { {header} {comparison} }).list(LIST, list)
}
