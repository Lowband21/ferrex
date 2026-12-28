//! Lists walked with a remote through the real loop. One press leads one entry
//! further, however long its words are, and past nothing.
use super::*;
use crate::domains::ui::{
    home_rows::runtime::layout::tests::fixture,
    search_sessions::{self, Focus, Message as Session, PAGE_SIZE},
    types::ViewState,
};
use uuid::Uuid;

const LONG: &str =
    "Films from the harbour between the wars, and the reels from the attic";

/// A television, and a small window with larger text.
const SCREENS: [(Size, f32); 2] = [
    (Size::new(1920.0, 1080.0), 1.0),
    (Size::new(1280.0, 720.0), 1.5),
];

/// Somebody has searched before and is on the page for a new search.
async fn remembered(searches: &[Uuid]) -> State {
    let mut state = fixture().await;
    drop(search_sessions::update(&mut state, Session::Fresh));
    state.domains.ui.state.search_sessions.rows = searches
        .iter()
        .enumerate()
        .map(|(index, id)| {
            let title = if index % 4 == 1 { LONG } else { "Rain" };
            let row = serde_json::json!({
                "id": id,
                "title": title,
                "discover": false,
                "updated_at": 0,
                "checkpoint": "",
                "revision": 1,
            });
            serde_json::from_value(row).unwrap()
        })
        .collect();
    state
}

/// The page on a screen of this size, with text this large.
async fn on_screen(state: State, size: Size, scale: f32) -> Frame {
    let mut frame = Frame::new(Box::new(state)).await;
    frame.size = size;
    frame.state.window_size = size;
    frame.state.domains.ui.state.size_provider =
        SizeProvider::new(ScalingContext::new().with_user_scale(scale));
    frame.layout_tick().await;
    frame
}

impl Frame {
    /// One press leads to `id`, and all of it is on screen.
    async fn leads(&mut self, direction: SpatialDirection, id: impl Into<Id>) {
        self.controller(SpatialAction::Move(direction)).await;
        self.layout_tick().await;
        self.assert_focused(id);
    }
}

/// Down and Up go through every search of a page. Right from each of them is
/// its own "Delete".
#[tokio::test]
async fn the_remote_reaches_every_search_and_what_deletes_it() {
    use SpatialDirection as D;
    let searches = (1..=PAGE_SIZE as u128 + 3)
        .map(Uuid::from_u128)
        .collect::<Vec<_>>();
    let (newer, older) = searches.split_at(PAGE_SIZE);
    for (size, scale) in SCREENS {
        let mut state = remembered(&searches).await;
        drop(search_sessions::update(&mut state, Session::History));
        let mut frame = on_screen(state, size, scale).await;
        frame.assert_focused(Focus::Back.id());
        for (page, searches, pager) in
            [(0, newer, Focus::Next), (1, older, Focus::Previous)]
        {
            let turned = Session::Page(page);
            drop(search_sessions::update(&mut frame.state, turned));
            let id = Focus::Back.id();
            frame.operate(Box::new(SetFocus { id }));
            for id in searches {
                frame.leads(D::Down, Focus::Open(*id).id()).await;
            }
            frame.leads(D::Down, pager.id()).await;
            for id in searches.iter().rev() {
                frame.leads(D::Up, Focus::Open(*id).id()).await;
                frame.leads(D::Right, Focus::Delete(*id).id()).await;
                frame.leads(D::Left, Focus::Open(*id).id()).await;
            }
            frame.leads(D::Up, Focus::New.id()).await;
        }
    }
}

#[tokio::test]
async fn back_to_top_returns_to_the_first_search_on_the_current_page() {
    use SpatialDirection as D;
    let searches = (1..=2 * PAGE_SIZE as u128)
        .map(Uuid::from_u128)
        .collect::<Vec<_>>();
    let mut state = remembered(&searches).await;
    // The focus request goes through the root reducer. Keep its initial
    // disk read pending so it cannot overwrite this fixture's history.
    drop(search_sessions::initialize(&mut state));
    drop(search_sessions::update(&mut state, Session::History));
    let mut frame = on_screen(state, Size::new(1280.0, 720.0), 1.5).await;
    drop(search_sessions::update(&mut frame.state, Session::Page(1)));
    let id = Focus::Back.id();
    frame.operate(Box::new(SetFocus { id }));
    let page = &searches[PAGE_SIZE..];
    for id in page {
        frame.leads(D::Down, Focus::Open(*id).id()).await;
    }
    assert!(frame.scrolled_in("history-scroll") >= frame.size.height);
    frame.settle_back_to_top();
    frame.assert_control_visible(&Id::from("tenfoot-header:BackToTop"));
    let task = tenfoot::update(&mut frame.state, Message::BackToTop).task;
    frame.drain(task).await;
    frame.layout_tick().await;
    assert_eq!(frame.state.domains.ui.state.search_sessions.page(), 1);
    assert_eq!(frame.scrolled_in("history-scroll"), 0.0);
    frame.assert_focused(Focus::Open(page[0]).id());
    frame.leads(D::Down, Focus::Open(page[1]).id()).await;
}

/// The field is so wide that its middle is nearer to the "Delete" of the
/// newest search than to the commands right below it.
#[tokio::test]
async fn the_remote_goes_from_the_search_field_to_the_commands_below_it() {
    use SpatialDirection as D;
    let searches = [1, 2, 3].map(Uuid::from_u128);
    for (size, scale) in SCREENS {
        let mut state = remembered(&searches).await;
        state.domains.search.state.tenfoot_keyboard.close();
        let mut frame = on_screen(state, size, scale).await;
        frame.leads(D::Down, Focus::History.id()).await;
        frame.leads(D::Down, Focus::Open(searches[0]).id()).await;
    }
}

/// Down and Up go through every source of a channel, between the commands above
/// the list and the one that follows it.
#[tokio::test]
async fn the_remote_reaches_every_source_of_a_channel() {
    use crate::domains::ui::{
        channels::{
            self,
            authoring::personal::{
                self, Message, model::*, programme::Section, selection,
            },
        },
        views::tenfoot::channels::tests as known,
    };
    use SpatialDirection as D;
    use ferrex_core::player_prelude::SeriesID;
    use ferrex_player_api::channels::StandardDesktopChannelsCapabilityV1;

    for scale in [1.0, 1.5] {
        let mut board = known::board();
        let channel = board.channel_id;
        board.sources = [
            ("News", Progress::Ordinary, CaughtUp::Wait),
            (LONG, Progress::Independent, CaughtUp::Repeat),
            ("Cartoons", Progress::Ordinary, CaughtUp::Wait),
        ]
        .map(|(title, progress, caught_up)| DraftSource {
            id: Uuid::new_v4(),
            target: SourceTarget::Series(SeriesID(Uuid::new_v4())),
            title: title.into(),
            progress,
            start: None,
            processing: Processing::AfterTurn,
            caught_up,
        })
        .into();
        let sources = board
            .sources
            .iter()
            .map(|source| FocusKey::BoardSource(channel, source.id))
            .map(|key| personal::focus_id(&key))
            .collect::<Vec<_>>();

        let mut state = fixture().await;
        state.domains.ui.state.view = ViewState::Channels;
        let window = iced::window::Id::unique();
        state.windows.set(WindowKind::Main, window);
        drop(channels::personal_root::synchronize(&mut state));
        let channels = &mut state.domains.ui.state.channels;
        // Nothing here asks a server.
        channels.personal_io = None;
        channels.personal_runtime = None;
        let personal = &mut channels.personal;
        personal.capability_checked = true;
        personal.limits = known::state().limits;
        personal.standard = Some(StandardDesktopChannelsCapabilityV1 {
            version: 1,
            presets: vec![],
            home_summaries_version: None,
            independent_selection_version: Some(1),
            recent_activity_version: None,
        });
        personal.channels.push(ChannelRow {
            id: channel,
            title: board.title.clone(),
            personal: true,
            archived: false,
        });
        personal.boards.insert(channel, board);
        personal.presentation.route = Route::Board(channel);
        personal.section = Section::Schedule;

        let size = Size::new(1920.0, 1080.0);
        let mut frame = on_screen(state, size, scale).await;
        let id = personal::action_id(&Message::Edit(channel));
        frame.operate(Box::new(SetFocus { id }));
        for source in &sources {
            frame.leads(D::Down, source.clone()).await;
        }
        let choices = selection::Message::Load(channel);
        let choices = personal::action_id(&Message::Selection(choices));
        frame.leads(D::Down, choices).await;
        for source in sources.iter().rev() {
            frame.leads(D::Up, source.clone()).await;
        }
        frame.leads(D::Up, "tenfoot-channel-desktop").await;
    }
}
