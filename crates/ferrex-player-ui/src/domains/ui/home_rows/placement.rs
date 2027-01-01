//! Account-specific Home placement from a collection or a Music library.
//! Use a complete read, including hidden rows. Closing the dialog never
//! undoes a write that already reached the server.
use super::runtime::{self, layout};
use crate::{
    common::messages::{ContentTaskAuthority, DomainMessage},
    domains::ui::{library_ui::LibraryUiMessage, messages::UiMessage},
    state::State,
};
use ferrex_core::{
    api::types::{
        collections::CollectionId,
        home::{AlbumCollection, AlbumCollectionRequest, AlbumOrder},
    },
    domain::home::collection_row_key,
    player_prelude::LibraryId,
};
use ferrex_player_api::home_layout::{
    HomeLayoutReadRequest, HomeLayoutReadResponse, HomeSourceAction,
};
use ferrex_player_kit::{action, dialog, dialog::Dialog, over};
use iced::{Element, Task};
use std::sync::Arc;
use uuid::Uuid;

#[derive(Debug, Clone)]
pub(crate) enum Source {
    Collection(CollectionId, String),
    Music(LibraryId),
}

#[derive(Debug, Clone)]
pub(crate) enum Action {
    Open(Source),
    Read(Uuid, Option<Arc<HomeLayoutReadResponse>>),
    Prepare(Uuid, AlbumOrder),
    Change(Uuid, bool),
    Reply(Uuid, Result<Option<AlbumCollection>, ()>),
    Move(Uuid, i8),
    Reload(Uuid),
    Close(Uuid),
}

fn event(action: Action) -> DomainMessage {
    runtime::message(runtime::Message::Placement(action))
}
fn open(source: Source) -> UiMessage {
    LibraryUiMessage::HomeRows(runtime::Message::Placement(Action::Open(
        source,
    )))
    .into()
}
pub(crate) fn music(library: LibraryId) -> UiMessage {
    open(Source::Music(library))
}
pub(crate) fn collection(id: CollectionId, title: &str) -> UiMessage {
    open(Source::Collection(id, title.into()))
}

#[derive(Debug)]
pub(super) struct Editor {
    authority: ContentTaskAuthority,
    visit: Uuid,
    source: Source,
    phase: Phase,
    read: Option<Arc<HomeLayoutReadResponse>>,
    position: usize,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Loading,
    Prepare,
    Edit,
    Saving,
    Saved,
    Retry,
}
impl Editor {
    fn current(&self, state: &State) -> bool {
        self.authority.server_url == state.server_url
            && self.authority.is_current(state)
            && self.read.as_ref().is_none_or(|r| {
                state
                    .content_access
                    .as_ref()
                    .is_some_and(|grant| r.is_current(grant))
            })
    }
    fn begin(&mut self) {
        let Some(read) = self.read.as_ref() else {
            self.phase = Phase::Retry;
            return;
        };
        match &self.source {
            Source::Music(_) => self.phase = Phase::Prepare,
            Source::Collection(id, _) => {
                let key = collection_row_key(*id);
                self.position = read
                    .wire
                    .rows
                    .iter()
                    .position(|r| r.row_key == key)
                    .unwrap_or(read.wire.rows.len());
                self.phase = Phase::Edit;
            }
        }
    }
    /// Keep the existing pin class and offer only valid insertion points.
    fn slots(&self) -> Option<Slots<'_>> {
        let read = self.read.as_ref()?;
        let Source::Collection(id, _) = &self.source else {
            return None;
        };
        let key = collection_row_key(*id);
        let placed = read.wire.rows.iter().find(|r| r.row_key == key);
        let rows: Vec<_> =
            read.wire.rows.iter().filter(|r| r.row_key != key).collect();
        let boundary = rows.partition_point(|r| r.pinned);
        let (first, last) = if placed.is_some_and(|r| r.pinned) {
            (0, boundary)
        } else {
            (boundary, rows.len())
        };
        Some(Slots {
            first,
            last,
            already: placed.is_some(),
            rows,
        })
    }
}
struct Slots<'a> {
    first: usize,
    last: usize,
    already: bool,
    rows: Vec<&'a ferrex_core::api::types::home::HomeRow>,
}

fn start(state: &mut State, source: Source) -> Task<DomainMessage> {
    let Some(authority) =
        ContentTaskAuthority::capture(state).filter(|a| a.is_current(state))
    else {
        return Task::none();
    };
    let Some(grant) = authority.snapshot.clone() else {
        return Task::none();
    };
    let visit = Uuid::new_v4();
    let request = HomeLayoutReadRequest::new(grant).negotiate_sources();
    let future = state.api_service.read_home_layout(request);
    state.domains.ui.state.home_rows.placement = Some(Editor {
        authority,
        visit,
        source,
        phase: Phase::Loading,
        read: None,
        position: 0,
    });
    Task::perform(future, move |result| {
        event(Action::Read(
            visit,
            result
                .ok()
                .filter(|r| r.wire.schema_version == 2)
                .map(Arc::new),
        ))
    })
}

pub(super) fn update(state: &mut State, action: Action) -> Task<DomainMessage> {
    if let Action::Open(source) = action {
        return start(state, source);
    }
    let editor = &state.domains.ui.state.home_rows.placement;
    if let Action::Close(visit) = action {
        if editor.as_ref().is_some_and(|p| p.visit == visit) {
            state.domains.ui.state.home_rows.placement = None;
        }
        return Task::none();
    }
    // A completed or uncertain write can change Home after the editor closes.
    if matches!(action, Action::Reply(_, Ok(None) | Err(()))) {
        layout::restart(state);
    }
    let Some(editor) = state.domains.ui.state.home_rows.placement.as_ref()
    else {
        return Task::none();
    };
    if !editor.current(state) {
        state.domains.ui.state.home_rows.placement = None;
        return Task::none();
    }
    let v = editor.visit;
    if matches!(action, Action::Reload(visit) if visit==v) {
        let source = editor.source.clone();
        return start(state, source);
    }
    let editor = state.domains.ui.state.home_rows.placement.as_mut().unwrap();
    let op = match action {
        Action::Read(visit, answer)
            if visit == v && editor.phase == Phase::Loading =>
        {
            editor.read = answer;
            editor.begin();
            return Task::none();
        }
        Action::Prepare(visit, order)
            if visit == v && editor.phase == Phase::Prepare =>
        {
            let Source::Music(library) = editor.source else {
                return Task::none();
            };
            HomeSourceAction::Albums(AlbumCollectionRequest { library, order })
        }
        Action::Move(visit, delta)
            if visit == v && editor.phase == Phase::Edit =>
        {
            if let Some(slots) = editor.slots() {
                editor.position = editor
                    .position
                    .saturating_add_signed(isize::from(delta))
                    .clamp(slots.first, slots.last);
            }
            return Task::none();
        }
        Action::Change(visit, place)
            if visit == v && editor.phase == Phase::Edit =>
        {
            let Source::Collection(id, _) = editor.source else {
                return Task::none();
            };
            let mutation = Uuid::now_v7();
            if place {
                HomeSourceAction::Place {
                    id,
                    index: editor.position,
                    mutation,
                }
            } else {
                HomeSourceAction::Remove { id, mutation }
            }
        }
        Action::Reply(visit, result)
            if visit == v && editor.phase == Phase::Saving =>
        {
            match result {
                Ok(Some(source)) => {
                    editor.source =
                        Source::Collection(source.collection_id, source.title);
                    editor.begin();
                }
                Ok(None) => editor.phase = Phase::Saved,
                Err(()) => editor.phase = Phase::Retry,
            }
            return layout::reconcile(state);
        }
        _ => return Task::none(),
    };
    let Some(read) = editor.read.as_ref() else {
        return Task::none();
    };
    let future = state.api_service.change_home_source(read, op);
    editor.phase = Phase::Saving;
    Task::perform(future, move |r| event(Action::Reply(v, r.map_err(|_| ()))))
}

pub(crate) fn compose<'a>(
    state: &'a State,
    page: Element<'a, DomainMessage>,
) -> Element<'a, DomainMessage> {
    over(page, editor(state))
}

fn editor(state: &State) -> Option<Dialog<'_, DomainMessage>> {
    let editor = state
        .domains
        .ui
        .state
        .home_rows
        .placement
        .as_ref()
        .filter(|e| e.current(state))?;
    let v = editor.visit;
    let kit = &state.domains.ui.state.size_provider.kit();
    let close = event(Action::Close(v));
    let exit = |word| {
        action(kit, word)
            .id("home-place-close")
            .on_press(close.clone())
    };
    let mut panel = dialog(kit, "Home rows", close.clone()).width(520.);
    if let Source::Collection(_, title) = &editor.source {
        panel = panel.note(title.as_str());
    }
    Some(match editor.phase {
        Phase::Loading=>panel.waits("Checking your Home rows…").action(exit("Close")),
        Phase::Saving=>panel.waits("Saving…").action(exit("Close")),
        Phase::Retry=>panel.say("Couldn’t confirm the change. Reload your Home rows before trying again.")
            .action(exit("Close")).action(action(kit,"Reload").lead().id("home-place-reload")
                .on_press(event(Action::Reload(v)))),
        Phase::Saved=>panel.say("Your Home rows are up to date.").action(exit("Done").lead()),
        Phase::Prepare=>{
            let choose=|order:AlbumOrder,id:&'static str|action(kit,order.title()).id(id)
                .on_press(event(Action::Prepare(v,order)));
            panel.say("Choose a collection that updates with this Music library.")
                .say("Ferrex reuses your collection or creates a private one. You choose where it appears next.")
                .push(choose(AlbumOrder::Added,"home-place-added"))
                .push(choose(AlbumOrder::Released,"home-place-released"))
                .action(exit("Cancel"))
        }
        Phase::Edit=>{
            let slots=editor.slots()?;
            let row=editor.position;
            let label=|i:usize|slots.rows.get(i).map(|r|format!("{}{}",r.title,
                if r.hidden {" · Hidden"} else if r.pinned {" · Pinned"} else {""}));
            let step=|word,id:&'static str,delta:i8,enabled:bool|
                action(kit,word).id(id).on_press_maybe(enabled.then(||event(Action::Move(v,delta))));
            let mut panel=panel.say(format!("Row {} of {}", row+1, slots.rows.len()+1));
            if let Some(name)=row.checked_sub(1).and_then(label) {
                panel=panel.say(format!("After {name}"));
            }
            if let Some(name)=label(row) { panel=panel.say(format!("Before {name}")); }
            let positions=iced::widget::row![
                step("Move up","home-place-up",-1,row>slots.first),
                step("Move down","home-place-down",1,row<slots.last)
            ].spacing(8.);
            panel=panel.push(positions);
            if slots.already {
                panel=panel.push(action(kit,"Remove from Home").id("home-place-remove")
                    .on_press(event(Action::Change(v,false))));
            }
            panel.action(exit("Cancel")).action(
                action(kit,if slots.already {"Save position"}else{"Add to Home"})
                    .lead().id("home-place-save").on_press(event(Action::Change(v,true))))
        }
    })
}
