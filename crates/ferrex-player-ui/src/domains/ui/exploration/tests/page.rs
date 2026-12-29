//! The page of a draft, used like a person would.
use super::{terminal_failure::failed_discover, *};
use crate::{
    common::input_focus::TextInputFocus,
    domains::{
        search::{
            SearchMessage,
            types::{SearchMediaTab, SearchPresentation},
        },
        ui::{
            search_sessions::Workspace,
            views::components::{
                search_dropdown::desktop_scope, search_workspace,
            },
            widgets::keyboard_action::NativeAction,
            windows::focus::SEARCH_WINDOW_INPUT_ID,
        },
    },
    infra::api_types::Media,
    testing::stage::Stage,
};
use ferrex_core::{
    api::types::search::GlobalSearchCard, player_prelude::MovieBatchId,
};
use ferrex_player_api::testing::{
    media_fixtures::movie_reference, stubs::api::edit_receipt,
};
use ferrex_player_kit::focus;
use ferrex_player_repository::media_repo::MediaRepo;
use iced::{
    Element, Rectangle, Size,
    advanced::widget::Operation,
    keyboard::{Modifiers, key::Named},
    widget::Id,
};
use std::collections::HashSet;

const RELEVANCE: DiscoveryConsideredSort = DiscoveryConsideredSort::Relevance;

/// The page as the main window shows it, with the keys that it keeps.
fn page(state: &State) -> Element<'_, DomainMessage> {
    crate::domains::ui::feedback_ui::alerts::compose(
        state,
        crate::domains::ui::windows::WindowKind::Main,
        desktop_scope(state, search_workspace::view(state, false)),
    )
}

/// The app on the page of a builder, with the server behind it.
struct Desk {
    state: State,
    api: Arc<TestApiService>,
    stage: Stage,
    folder: tempfile::TempDir,
}

impl Desk {
    async fn new(width: f32, height: f32) -> Self {
        let folder = tempfile::tempdir().unwrap();
        let (mut state, api) = fixture(&folder.path().join("draft")).await;
        state.domains.ui.state.search_sessions.workspace = Workspace::Builder;
        state.domains.search.state.presentation = SearchPresentation::Overlay;
        Self {
            state,
            api,
            stage: Stage::new(width, height),
            folder,
        }
    }

    /// The same with a draft that has three picks.
    async fn with_picks(width: f32, height: f32) -> (Self, DiscoveryOperation) {
        let mut desk = Self::new(width, height).await;
        let draft = start(&mut desk.state, &desk.api).await;
        (desk, draft)
    }

    fn draft(&self) -> &ExplorationState {
        &self.state.domains.ui.state.exploration
    }

    fn journal(&self) -> &Journal {
        self.draft().journal.as_ref().unwrap()
    }

    fn scale(&mut self, scale: f32) {
        let sizes = &mut self.state.domains.ui.state.scaling_context;
        sizes.set_user_scale(scale);
        crate::domains::settings::update::refresh_scaled_runtime(
            &mut self.state,
        );
    }

    /// Puts a page of titles on the server that were not picked.
    fn serve(&self, cursor: Option<&str>, titles: DiscoveryConsideredPage) {
        self.api.set_discovery_considered_page(
            titles.proposal_id,
            cursor.map(str::to_owned),
            RELEVANCE,
            titles,
        );
    }

    /// How far down the page is scrolled.
    fn offset(&self) -> f32 {
        self.state.domains.search.state.window_scroll_offset
    }

    /// The part of a control that can be seen.
    fn find(&mut self, control: impl Into<Id>) -> Option<Rectangle> {
        self.stage.find(page(&self.state), control.into())
    }

    /// Where a control is that lies in the window as a whole.
    fn in_sight(&mut self, control: &'static str) -> Rectangle {
        let size = self.stage.size;
        let place = self.find(control);
        let place = place.unwrap_or_else(|| panic!("{control} in {size:?}"));
        let ends = (place.x + place.width, place.y + place.height);
        assert!(
            place.x > -0.5
                && place.y > -0.5
                && ends.0 < size.width + 0.5
                && ends.1 < size.height + 0.5,
            "{control} at {place:?} in {size:?}"
        );
        place
    }

    fn says(&mut self, words: &str) -> bool {
        self.stage.find(page(&self.state), words).is_some()
    }

    /// Puts the keyboard on a control, which brings it into sight.
    fn reach(&mut self, control: impl Into<Id>) {
        let goes = focus::on::<()>(control.into());
        self.stage.operate(page(&self.state), goes);
    }

    fn held(&mut self) -> TextInputFocus {
        self.stage.with(page(&self.state), |page, renderer, _| {
            let mut held = TextInputFocus::default();
            page.operate(renderer, &mut held);
            held
        })
    }

    fn holds(&mut self, control: impl Into<Id>) -> bool {
        self.held().holder == Some(control.into())
    }

    /// Does what the page asks for, with everything that follows from it.
    async fn hear(&mut self, said: Vec<DomainMessage>) {
        for message in said {
            let task = crate::update::update(&mut self.state, message);
            drain(&mut self.state, task).await;
        }
    }

    /// Lets a frame pass. The page tells then where it was scrolled to.
    async fn rest(&mut self) {
        let said = self.stage.wait(page(&self.state), 16);
        self.hear(said).await;
    }

    async fn key(&mut self, key: Named, modifiers: Modifiers) {
        self.rest().await;
        let said = self.stage.key(page(&self.state), key, modifiers);
        self.hear(said).await;
        self.rest().await;
    }

    async fn enter(&mut self) {
        self.key(Named::Enter, Modifiers::empty()).await;
    }

    /// Presses Enter, and keeps back what the server answers to that.
    fn ask(&mut self) -> Task<DomainMessage> {
        let enter = Modifiers::empty();
        let said = self.stage.key(page(&self.state), Named::Enter, enter);
        let said = said.into_iter();
        let asks = said.map(|one| crate::update::update(&mut self.state, one));
        Task::batch(asks.collect::<Vec<_>>())
    }

    /// The names of the controls that have no ID.
    fn nameless(&mut self) -> Vec<String> {
        self.stage.with(page(&self.state), |page, renderer, _| {
            let mut nameless = Nameless::default();
            page.operate(renderer, &mut nameless);
            nameless.words
        })
    }
}

/// Finds controls that can be pressed and have no ID. The remote cannot find
/// them, and they lose the keyboard as soon as their word changes.
#[derive(Default)]
struct Nameless {
    here: bool,
    words: Vec<String>,
}

impl Operation for Nameless {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation)) {
        operate(self);
    }

    fn custom(
        &mut self,
        id: Option<&Id>,
        _: Rectangle,
        state: &mut dyn std::any::Any,
    ) {
        self.here = id.is_none() && state.is::<NativeAction<DomainMessage>>();
    }

    fn text(&mut self, _: Option<&Id>, _: Rectangle, words: &str) {
        if std::mem::take(&mut self.here) {
            self.words.push(words.to_owned());
        }
    }
}

/// The same draft after a change of its picks.
fn refined(draft: &DiscoveryOperation) -> DiscoveryOperation {
    let mut refined = draft.clone();
    refined.request_id = Uuid::new_v4();
    refined.record.proposal_id = Uuid::new_v4();
    refined.record.proposal.as_mut().unwrap().id = refined.record.proposal_id;
    refined.proposal_revision = Some("refined".into());
    refined
}

/// Among the titles that were not picked, a page that does not come changes
/// nothing but the words beside the buttons.
#[tokio::test]
async fn a_page_that_does_not_come_leaves_everything_in_its_place() {
    let (before, next) = (
        "exploration:previous-considered",
        "exploration:considered-next",
    );
    let lost = "The titles did not load";
    for previews in [false, true] {
        let (mut desk, draft) = Desk::with_picks(1200.0, 900.0).await;
        let (draft, opens) = if previews {
            let refined = refined(&draft);
            let shown = &mut desk.state.domains.ui.state.exploration;
            shown.preview = Some(refined.clone());
            (refined, Message::Resume)
        } else {
            (draft, Message::ConsideredSort(RELEVANCE))
        };
        let first = considered_page(&draft, 0, 12, Some("second".into()));
        desk.serve(None, first.clone());
        act(&mut desk.state, opens).await;
        let origin: Place = (None, vec![]);
        assert_eq!(desk.draft().displayed_considered_place(), origin);

        desk.reach(next);
        desk.rest().await;
        let place = desk.find(next).unwrap();
        desk.enter().await;
        assert!(desk.says(lost));
        assert!(desk.find("alert-dismiss").is_some());
        desk.key(Named::Escape, Modifiers::empty()).await;
        assert!(!desk.says(lost));
        assert_eq!(desk.draft().displayed_considered_place(), origin);
        assert!(desk.holds(next));
        let still = desk.find(next).unwrap();
        assert!((still.y - place.y).abs() <= 1.0, "{place:?}, {still:?}");
        if !previews {
            // Whoever starts the app again does not start on the lost page.
            let saved = std::fs::read(desk.folder.path().join("draft"));
            let saved: Journal =
                serde_json::from_slice(&saved.unwrap()).unwrap();
            assert_eq!(saved.considered_cursor, None);
        }

        desk.serve(Some("second"), considered_page(&draft, 12, 1, None));
        desk.enter().await;
        assert!(!desk.says(lost));
        let second: Place = (Some("second".into()), vec![None]);
        assert_eq!(desk.draft().displayed_considered_place(), second);
        assert!(
            desk.holds(next),
            "another page has another number of titles"
        );

        // The way back is as careful, here with a page of another draft.
        let mut other = first.clone();
        other.evidence_revision = "superseded".into();
        desk.serve(None, other);
        desk.reach(before);
        desk.enter().await;
        assert!(desk.says(lost));
        assert!(desk.find("alert-dismiss").is_some());
        desk.key(Named::Escape, Modifiers::empty()).await;
        assert!(!desk.says(lost));
        assert_eq!(desk.draft().displayed_considered_place(), second);
        desk.serve(None, first);
        desk.enter().await;
        assert!(!desk.says(lost));
        assert_eq!(desk.draft().displayed_considered_place(), origin);
    }
}

#[tokio::test]
async fn the_orders_stay_while_another_one_loads() {
    let (mut desk, draft) = Desk::with_picks(1200.0, 900.0).await;
    let order = DiscoveryConsideredSort::Title;
    let titles = considered_page(&draft, 0, 2, None);
    let id = draft.record.proposal_id;
    desk.api
        .set_discovery_considered_page(id, None, order, titles);
    let by_title = "exploration:considered-sort:Title";
    desk.reach(by_title);
    desk.rest().await;
    let answer = desk.ask();
    assert!(desk.draft().displayed_considered_loading());
    assert!(desk.holds(by_title));
    drop(desk.ask());
    drain(&mut desk.state, answer).await;
    assert!(!desk.draft().displayed_considered_loading());
    assert_eq!(desk.draft().displayed_considered_sort(), order);
    assert!(desk.holds(by_title));
    let asked = desk.api.discovery_considered_requests();
    let asked = asked.iter().filter(|(.., sort)| *sort == order);
    assert_eq!(asked.count(), 1, "the second press came too early");
}

/// The ways on after a build that stopped wait in their places while its
/// status is read once more.
#[tokio::test]
async fn the_ways_on_stay_while_the_status_is_read() {
    let mut desk = Desk::new(900.0, 700.0).await;
    let kind = DiscoveryFailureKind::ProviderOutput;
    failed_discover(&mut desk.state, &desk.api, Some(kind)).await;
    let check = "exploration-check-failed";
    let ways = [
        "exploration-retry-failed",
        "exploration-edit-failed",
        check,
        "exploration-failure-details",
    ];
    desk.reach(check);
    desk.rest().await;
    let places = ways.map(|way| desk.find(way));
    assert!(places.iter().all(Option::is_some), "{places:?}");
    let answer = desk.ask();
    assert!(desk.draft().loading);
    assert_eq!(ways.map(|way| desk.find(way)), places);
    assert!(desk.holds(check));
    drain(&mut desk.state, answer).await;
    assert!(!desk.draft().loading);
    assert_eq!(ways.map(|way| desk.find(way)), places);
    assert!(desk.holds(check));
    // A failed status check stays in the open recovery dialog.
    let error = "The server did not answer. Try it again later.";
    desk.state.domains.ui.state.exploration.error = Some(error.into());
    assert!(desk.says(error));
    assert_eq!(ways.map(|way| desk.find(way)), places);
    assert!(desk.holds(check));
}

/// A title that was only considered has the same buttons as a pick.
#[tokio::test]
async fn a_title_that_was_only_considered_opens_and_can_be_saved() {
    for way in ["search-details", "search-save-action"] {
        let mut desk = Desk::new(1200.0, 900.0).await;
        let libraries = desk.api.fetch_libraries().await.unwrap();
        let library = libraries[0].id;
        edit_receipt(desk.state.content_access.as_mut().unwrap(), |access| {
            access.permitted_library_ids = vec![library];
        });
        let access = desk.state.content_access.as_deref().cloned();
        desk.api.set_content_access_snapshot(access);
        let known = rkyv::to_bytes::<rkyv::rancor::Error>(&libraries).unwrap();
        *desk.state.media_repo.write() = Some(MediaRepo::new(known).unwrap());
        let draft = start(&mut desk.state, &desk.api).await;

        let film = movie_reference(library, MovieBatchId(1), 5);
        let id = MediaID::Movie(film.id);
        let button = format!("{way}:considered:{id}:movie:{}", film.id);
        let mut titles = considered_page(&draft, 0, 1, None);
        titles.items[0].media_id = id;
        titles.items[0].card = Some(GlobalSearchCard {
            id: "considered".into(),
            media_id: id,
            library_id: library,
            title: "Movie 005".into(),
            subtitle: None,
            year: None,
            poster_iid: None,
            poster_path: None,
            media: Media::Movie(Box::new(film)),
        });
        desk.serve(None, titles);
        act(&mut desk.state, Message::ConsideredSort(RELEVANCE)).await;

        let chosen = desk.state.domains.search.state.selected_index;
        desk.reach(button.clone());
        assert!(desk.holds(button));
        drop(desk.ask());
        let saves = desk.state.domains.ui.state.collection_save.visible;
        assert_eq!(saves, way == "search-save-action", "{way}");
        let search = &desk.state.domains.search.state;
        assert_eq!(search.error, None, "{way}");
        assert_eq!(search.presentation, SearchPresentation::Hidden, "{way}");
        assert_eq!(search.selected_index, chosen, "it is no pick");
    }
}

#[tokio::test]
async fn every_control_of_a_draft_can_be_found_by_its_id() {
    let none: Vec<String> = vec![];
    let [kept, other, gone, _] = ids()[..] else {
        panic!()
    };
    let (mut desk, draft) = Desk::with_picks(1400.0, 900.0).await;
    let quality = DiscoveryRefinementTarget::Quality {
        media_id: other,
        quality: "Warmth".into(),
    };
    let journey = [
        ("nothing", Message::Resume),
        ("a locked title", Message::Keep(kept)),
        ("a removed title", Message::Exclude(gone)),
        ("a form for one title", Message::Refine(Some(other))),
        ("a form for a quality", Message::Target(quality)),
        ("a form for some titles", Message::SelectionScope(true)),
        ("no form", Message::CloseRefine),
        ("a form for a collection", Message::ReviewSave),
        ("no form for a collection", Message::CloseSave),
    ];
    for (with, message) in journey {
        act(&mut desk.state, message).await;
        assert_eq!(desk.nameless(), none, "with {with}");
    }
    desk.state.domains.ui.state.exploration.preview = Some(refined(&draft));
    act(&mut desk.state, Message::Resume).await;
    assert_eq!(desk.nameless(), none, "with a change of the picks");

    let mut desk = Desk::new(1400.0, 900.0).await;
    act(&mut desk.state, Message::BuildOptions).await;
    assert_eq!(desk.nameless(), none, "with the build options");
    let kind = DiscoveryFailureKind::ProviderOutput;
    failed_discover(&mut desk.state, &desk.api, Some(kind)).await;
    act(&mut desk.state, Message::FailureDetails).await;
    act(&mut desk.state, Message::EditFailed).await;
    assert_eq!(desk.nameless(), none, "with a build that stopped");
}

#[tokio::test]
async fn the_form_for_a_collection_ends_in_sight_in_every_window() {
    let (mut desk, _) = Desk::with_picks(1440.0, 900.0).await;
    act(&mut desk.state, Message::ReviewSave).await;
    let sizes = [
        Size::new(1440.0, 900.0),
        Size::new(900.0, 600.0),
        Size::new(646.0, 369.0),
        Size::new(480.0, 270.0),
    ];
    for scale in [1.0, 1.5] {
        desk.scale(scale);
        for size in sizes {
            desk.stage.reset(size);
            for way in ["exploration-create", "exploration:close-save"] {
                let place = desk.in_sight(way);
                let whole = place.height > 35.0 * scale;
                assert!(whole, "{way} in {size:?} at {scale}: {place:?}");
            }
        }
    }
}

/// Whoever pushes the form aside to see more of the picks finds everything in
/// it again, also in a window that has no room for its seam.
#[tokio::test]
async fn the_form_for_a_collection_waits_behind_its_seam() {
    let picks = ids();
    let (mut desk, _) = Desk::with_picks(1400.0, 900.0).await;
    act(&mut desk.state, Message::ReviewSave).await;
    act(&mut desk.state, Message::SaveTitle("One to watch".into())).await;
    act(&mut desk.state, Message::SaveMember(picks[0])).await;
    act(&mut desk.state, Message::SavePin(picks[1])).await;
    let entered = |desk: &Desk| {
        let save = desk.journal().save.as_ref();
        let save = save.expect("the form is still there");
        (
            save.title.clone(),
            save.reviewed.clone(),
            save.pinned.clone(),
        )
    };
    let before = entered(&desk);
    let (form, back) = ("exploration-create", "exploration:review-save");
    for width in [1400.0, 900.0] {
        desk.stage.size.width = 1400.0;
        assert!(desk.find(form).is_some() && desk.find(back).is_none());
        // Enter on the seam does what pushing it to the edge does.
        desk.reach("seam:search.save");
        desk.enter().await;
        desk.stage.size.width = width;
        assert!(desk.find(form).is_none(), "it still shows in {width}");
        assert_eq!(entered(&desk), before);
        // Escape leaves the page then, and not the form.
        let escape = DomainMessage::Search(SearchMessage::HandleEscape);
        drop(crate::update::update(&mut desk.state, escape));
        assert_eq!(entered(&desk), before);
        desk.in_sight(back);
        desk.reach(back);
        desk.enter().await;
        assert!(desk.find(form).is_some(), "it does not show in {width}");
        assert_eq!(entered(&desk), before);
    }
}

/// The cards get other sizes when the form for a collection opens beside them,
/// and when the window does. The title at the top stays there, and all of them
/// are back in their places when that is over.
#[tokio::test]
async fn the_titles_stay_where_they_are_when_the_cards_change() {
    let picks = (0..3).map(|at| Id::from(format!("search-result:{at}")));
    let others = (1000..1012).map(|title| {
        let title = MediaID::Movie(MovieID(Uuid::from_u128(title)));
        Id::from(format!("considered-candidate:{title}"))
    });
    let titles: Vec<_> = picks.chain(others).collect();
    let top = |desk: &mut Desk| {
        let mut all = titles.iter().cloned();
        all.find(|title| desk.find(title.clone()).is_some())
    };
    for width in [900.0, 1500.0] {
        let (mut desk, draft) = Desk::with_picks(width, 800.0).await;
        desk.serve(None, considered_page(&draft, 0, 12, None));
        act(&mut desk.state, Message::ConsideredSort(RELEVANCE)).await;
        // Beside the cards, which scroll on their own. It gets to the last
        // words about the draft, to the picks, and to the other titles.
        desk.stage.point(page(&desk.state), width - 26.0, 500.0);
        for lines in [2.0, 12.0, 40.0] {
            let said = desk.stage.wheel(page(&desk.state), lines);
            desk.hear(said).await;
            desk.rest().await;
            let (offset, title) = (desk.offset(), top(&mut desk));
            let here = format!("{offset} in {width}");
            assert!(offset > 0.0, "it does not scroll");
            let back = |desk: &Desk| (desk.offset() - offset).abs() < 1.0;

            act(&mut desk.state, Message::ReviewSave).await;
            desk.rest().await;
            assert!(desk.find("exploration-create").is_some());
            assert_eq!(top(&mut desk), title, "beside a form at {here}");
            act(&mut desk.state, Message::CloseSave).await;
            desk.rest().await;
            assert!(desk.find("exploration-create").is_none());
            assert!(back(&desk), "{} after the form at {here}", desk.offset());

            desk.stage.size.width -= 400.0;
            desk.rest().await;
            assert_eq!(top(&mut desk), title, "narrower at {here}");
            desk.stage.size.width += 400.0;
            desk.rest().await;
            assert!(back(&desk), "{} once more at {here}", desk.offset());
        }
    }
}

#[tokio::test]
async fn a_change_of_the_picks_is_taken_at_the_bottom_of_the_page() {
    let (mut desk, draft) = Desk::with_picks(900.0, 700.0).await;
    desk.state.domains.ui.state.exploration.preview = Some(refined(&draft));
    act(&mut desk.state, Message::Resume).await;
    // The automatic read of alternatives failed. The choices for the
    // actual preview must still be available without dismissing anything.
    assert!(desk.draft().considered_error.is_some());
    assert!(desk.find("alert-dismiss").is_none());
    for way in ["exploration:cancel", "exploration:apply"] {
        let place = desk.in_sight(way);
        assert!(place.y > 600.0, "{way} is at {place:?}");
    }
    let take = desk.in_sight("exploration:apply").center();
    desk.stage.point(page(&desk.state), take.x, take.y);
    desk.stage.press(page(&desk.state));
    let said = desk.stage.release(page(&desk.state));
    let takes = |one: &DomainMessage| {
        matches!(
            one,
            DomainMessage::Ui(UiMessage::Exploration(Message::Apply))
        )
    };
    assert!(said.iter().any(takes), "{said:?}");
}

/// The page has forms and many buttons. Tab goes through all of them, and
/// comes round to the input again.
#[tokio::test]
async fn tab_reaches_every_control_of_a_draft() {
    let picks = &ids()[..3];
    let (mut desk, _) = Desk::with_picks(1200.0, 900.0).await;
    let mut everywhere = vec![
        "search-history-action".to_owned(),
        "search-close-action".into(),
        "exploration:considered-sort:Year".into(),
        "exploration:refine-remaining".into(),
        "exploration:review-save".into(),
        view::REFINEMENT_INPUT.into(),
    ];
    everywhere.extend(picks.iter().map(|id| format!("exploration-keep:{id}")));
    let input = Id::new(SEARCH_WINDOW_INPUT_ID);
    for form in [false, true] {
        if form {
            act(&mut desk.state, Message::Refine(Some(picks[1]))).await;
            act(&mut desk.state, Message::Instruction("Warmer".into())).await;
            let of_the_form = [
                "exploration:refine-quality",
                "exploration:selection-scope:true",
                "exploration-preview",
                "exploration:close-refine",
            ];
            everywhere.extend(of_the_form.map(str::to_owned));
        }
        desk.reach(input.clone());
        let mut reached = Vec::new();
        for _ in 0..80 {
            desk.key(Named::Tab, Modifiers::empty()).await;
            let held = desk.held();
            assert!(held.taken, "Tab lets go after {reached:?}");
            if held.holder.as_ref() == Some(&input) {
                break;
            }
            reached.extend(held.holder);
        }
        assert!(desk.holds(input.clone()), "it does not come round");
        for control in &everywhere {
            let control = Id::from(control.clone());
            assert!(reached.contains(&control), "{control:?}, form: {form}");
        }
        let once: HashSet<_> = reached.iter().cloned().collect();
        assert_eq!(once.len(), reached.len(), "{reached:?}");
        desk.key(Named::Tab, Modifiers::SHIFT).await;
        assert_eq!(desk.held().holder.as_ref(), reached.last());
    }
}

#[tokio::test]
async fn the_ring_goes_along_to_the_other_kind_of_titles() {
    let (mut desk, _) = Desk::with_picks(1200.0, 900.0).await;
    desk.reach("search-tab:Movies");
    desk.key(Named::Tab, Modifiers::CTRL).await;
    let search = &desk.state.domains.search.state;
    assert_eq!(search.media_tab, SearchMediaTab::Series);
    assert!(desk.holds("search-tab:Series"));
}

/// The reasons for a pick open while the keyboard is on the way to them.
/// They can be kept, and closed without closing the page.
#[tokio::test]
async fn the_reasons_open_stay_and_close_by_keyboard() {
    let (mut desk, _) = Desk::with_picks(1200.0, 900.0).await;
    let target = presentation::why::target(&desk.state, ids()[0]).unwrap();
    let way = view::why::trigger_id(&target);
    desk.reach(way.clone());
    desk.rest().await;
    let open = |desk: &Desk| {
        let why = &desk.draft().presentation.why;
        (why.target().is_some(), why.pinned())
    };
    assert_eq!(open(&desk), (true, false));
    desk.enter().await;
    assert_eq!(open(&desk), (true, true));
    desk.key(Named::Escape, Modifiers::empty()).await;
    assert_eq!(open(&desk), (false, false));
    let search = &desk.state.domains.search.state;
    assert!(search.presentation.is_open(), "the page is still there");
    assert!(desk.holds(way));
}

/// Another press on what is chosen already keeps what was entered for it.
#[tokio::test]
async fn another_press_on_the_chosen_one_keeps_what_was_entered() {
    let (mut desk, _) = Desk::with_picks(1200.0, 900.0).await;
    let [one, other, ..] = ids()[..] else {
        panic!()
    };
    let quality = DiscoveryRefinementTarget::Quality {
        media_id: one,
        quality: "Warmth".into(),
    };
    act(&mut desk.state, Message::Refine(Some(one))).await;
    act(&mut desk.state, Message::Target(quality)).await;
    act(&mut desk.state, Message::SelectionScope(true)).await;
    act(&mut desk.state, Message::Select(other)).await;
    for chosen in [
        "exploration:refine-quality",
        "exploration:selection-scope:true",
    ] {
        desk.reach(chosen);
        assert!(desk.holds(chosen));
        desk.enter().await;
        let draft = desk.journal().draft.as_ref().unwrap();
        assert!(
            matches!(&draft.target, DiscoveryRefinementTarget::Quality {
                quality, ..
            } if quality == "Warmth"),
            "{chosen}"
        );
        assert!(
            matches!(&draft.scope, DiscoveryRefinementScope::Selection {
                media_ids
            } if media_ids[..] == [other]),
            "{chosen}"
        );
    }
}
