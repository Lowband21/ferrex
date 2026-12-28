//! Exercise the real shell and artwork pipeline with an admitted Home response.
mod inline;

use super::*;
use crate::{
    domains::ui::{
        home_rows::runtime::layout::{poster_key, snapshot, visit},
        menu::{self, MenuButton, PosterMenuMessage},
        tabs::TabId,
        windows::WindowKind,
    },
    state::InterfaceMode,
};
use ferrex_core::{
    api::types::discovery::{
        DiscoveryItem, DiscoveryMediaType, DiscoveryPlaybackAction,
        DiscoveryPlaybackHint,
    },
    player_prelude::{
        ImageRequest, ImageSize, Media, TheaterPlateViewport,
        theater_plate_backdrop_size_for_viewport,
    },
};
use iced::{Size, advanced::renderer::Headless};
use iced_runtime::user_interface::Cache;

// Film, year and IDs for the sample library. The first three are also the
// poster IDs in the individual result tests.
const TITLES: [(&str, &str, u16, u128); 9] = [
    ("arrival", "Arrival", 2016, 7),
    ("blade-runner-2049", "Blade Runner 2049", 2017, 32),
    ("annihilation", "Annihilation", 2018, 33),
    ("stalker", "Stalker", 1979, 34),
    ("truman-show", "The Truman Show", 1998, 35),
    ("lighthouse", "The Lighthouse", 2019, 36),
    ("grand-budapest-hotel", "The Grand Budapest Hotel", 2014, 37),
    ("fantastic-mr-fox", "Fantastic Mr. Fox", 2009, 38),
    ("spirited-away", "Spirited Away", 2001, 39),
];

fn seed(state: &State) {
    crate::infra::service_registry::init_registry(state.image_service.clone());
    let screen = TheaterPlateViewport::from_logical_size(
        state.window_size.width,
        state.window_size.height,
    );
    let backdrop = theater_plate_backdrop_size_for_viewport(screen);
    let display = &state.domains.settings.display;
    for (index, (name, _, _, _)) in TITLES.iter().enumerate() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../design/assets/curated-cinema-001")
            .join(name);
        for (file, id, sizes) in [
            (
                "poster.jpg",
                701,
                vec![
                    ImageSize::Poster(display.library_poster_quality),
                    ImageSize::Poster(display.detail_poster_quality),
                ],
            ),
            ("backdrop.jpg", 801, vec![backdrop]),
        ] {
            let image = ::image::open(dir.join(file)).unwrap().into_rgba8();
            let bytes = image.as_raw().len() as u64;
            let handle = iced::widget::image::Handle::from_rgba(
                image.width(),
                image.height(),
                image.into_raw(),
            );
            for size in sizes {
                load_review_art(
                    state,
                    &ImageRequest::new(
                        Uuid::from_u128(id + index as u128),
                        size,
                    ),
                    handle.clone(),
                    bytes,
                );
            }
        }
    }
}

fn selected() -> Media {
    let Media::Movie(mut m) = movie_reference() else {
        unreachable!()
    };
    let (_, name, _, id) = TITLES[1];
    m.id = MovieID(Uuid::from_u128(id));
    m.file.media_id = MediaID::Movie(m.id);
    m.title = name.to_owned().into();
    m.details.title = name.to_owned();
    m.details.overview = Some("A search for a missing blade runner takes a Los Angeles officer beyond the city.".into());
    m.details.runtime = Some(164);
    m.details.release_date = Some("2017-10-06".into());
    m.details.primary_poster_iid = Some(Uuid::from_u128(702));
    m.details.primary_backdrop_iid = Some(Uuid::from_u128(802));
    Media::Movie(m)
}

fn root(state: &State) -> iced::Element<'_, DomainMessage> {
    crate::view::view(state, state.windows.get(WindowKind::Main).unwrap())
}

// The player feeds shelf measurements back to the TV layout on redraw.
// Dropping these messages leaves the menu in the space of a shorter cover.
fn draw_home(
    renderer: &mut iced::Renderer,
    state: &mut State,
    mut cache: Cache,
    name: &str,
) -> Cache {
    use crate::domains::ui::views::tenfoot::home::{
        TenFootHomeMessage, update_tenfoot_home,
    };
    use iced::{Event, mouse};

    let size = state.window_size;
    if state.interface_mode.is_tenfoot() {
        tenfoot::synchronize_controller(state);
        assert!(tenfoot::controller_binding(state).is_some());
        let mut ui = iced_runtime::UserInterface::build(
            root(state),
            size,
            cache,
            renderer,
        );
        let mut messages = Vec::new();
        let _ = ui.update(
            &[Event::Window(iced::window::Event::RedrawRequested(
                iced::time::Instant::now(),
            ))],
            mouse::Cursor::Unavailable,
            renderer,
            &mut iced::advanced::clipboard::Null,
            &mut messages,
        );
        cache = ui.into_cache();
        for message in messages {
            if let DomainMessage::Ui(UiMessage::TenFootHome(
                row @ TenFootHomeMessage::RowMeasured { .. },
            )) = message
            {
                drop(update_tenfoot_home(state, row));
            }
        }
    }
    draw_frame(renderer, root(state), size, cache, name, &[])
}

#[tokio::test]
#[ignore = "full player, native posters and title pages with software Vulkan"]
async fn from_home_to_a_shared_credit_and_back_in_the_player() {
    super::load_fonts();
    let mut renderer = <iced::Renderer as Headless>::new(
        iced::Font::with_name("Inter"),
        iced::Pixels(16.),
        None,
    )
    .await
    .unwrap();
    for (name, mode, size) in [
        ("desk", InterfaceMode::Desktop, Size::new(1440., 900.)),
        ("remote", InterfaceMode::TenFoot, Size::new(1280., 720.)),
    ] {
        let source = ConnectionNode::Work(movie());
        let next = MediaID::Movie(MovieID(Uuid::from_u128(32)));
        let mut page = cinema();
        page.title = "Arrival".into();
        let mut director = page.groups[0].clone();
        director.items.remove(0);
        director.items[0].reasons = vec!["Science Fiction".into()];
        let mut subject = page.groups[1].clone();
        subject.title = "First contact".into();
        subject.items[0].reasons = vec!["Science Fiction".into()];
        subject.actions[0].request.topic = Some("keyword:first-contact".into());
        subject.actions[1].request.filters.without =
            subject.actions[0].request.topic.clone();
        subject.interest.as_mut().unwrap().topic =
            "keyword:first-contact".into();
        page.groups = vec![director, subject];
        let mut further = cinema();
        further.title = "Blade Runner 2049".into();
        further.groups.truncate(1);
        further.groups[0].items.truncate(1);
        let arrival = &mut further.groups[0].items[0];
        arrival.open.as_mut().unwrap().media_id = movie();
        arrival.actions[0].request.source = source;
        for (response, seed) in [
            (&mut page, source),
            (&mut further, ConnectionNode::Work(next)),
        ] {
            for action in response
                .actions
                .iter_mut()
                .chain(response.groups.iter_mut().flat_map(|g| &mut g.actions))
            {
                action.request.source = seed;
            }
        }
        let (mut state, server) = fixture_transport(
            |home| {
                let template = home.rows[0].clone();
                home.rows =
                    ["Science fiction", "Weekend films", "Recently added"]
                        .into_iter()
                        .enumerate()
                        .map(|(r, title)| {
                            let mut row = template.clone();
                            row.title = title.into();
                            row.row_key = format!("collection_{r}");
                            row.collection_id = Some(CollectionId(
                                Uuid::from_u128(70 + r as u128),
                            ));
                            row.position = r as u32;
                            row.items = (0..TITLES.len())
                                .map(|i| {
                                    let index = (i + 4 * r) % TITLES.len();
                                    let (_, title, year, id) = TITLES[index];
                                    let id = Uuid::from_u128(id);
                                    let mut item = DiscoveryItem::new(
                                        MediaID::Movie(MovieID(id)),
                                        title,
                                    );
                                    item.poster_iid = Some(Uuid::from_u128(
                                        701 + index as u128,
                                    ));
                                    item.backdrop_iid = Some(Uuid::from_u128(
                                        801 + index as u128,
                                    ));
                                    item.release_year = Some(year);
                                    item.playback =
                                        Some(DiscoveryPlaybackAction {
                                            target_media_id: id,
                                            target_media_type:
                                                DiscoveryMediaType::Movie,
                                            hint: DiscoveryPlaybackHint::Play,
                                        });
                                    item
                                })
                                .collect();
                            row
                        })
                        .collect();
            },
            vec![
                route(ConnectionRequest::new(source), page.clone()),
                reference_route(next, selected()),
                route(
                    ConnectionRequest::new(ConnectionNode::Work(next)),
                    further.clone(),
                ),
                route(
                    ConnectionRequest::new(ConnectionNode::Work(next)),
                    further,
                ),
                route(ConnectionRequest::new(source), page),
            ],
        )
        .await;
        state.interface_mode = mode;
        state.window_size = size;
        state
            .windows
            .set(WindowKind::Main, iced::window::Id::unique());
        state.windows.focused = state.windows.get(WindowKind::Main);
        state.domains.settings.display.reduce_poster_motion = true;
        state.tab_manager.get_or_create_tab(TabId::Home);
        state.tab_manager.set_active_tab(TabId::Home);
        crate::domains::ui::home_rows::runtime::initialize(&mut state);
        if state.interface_mode.is_tenfoot() {
            tenfoot::synchronize_controller(&mut state);
        }
        input_focus::synchronize(&mut state);
        seed(&state);
        let original = state.domains.ui.state.navigation.caller();
        let home = snapshot(&state).unwrap();
        let item = home.occurrences(&home.wire().rows[0]).next().unwrap().0;
        let key = poster_key(visit(&state), &item);
        if !state.interface_mode.is_tenfoot() {
            state.domains.ui.state.hovered_media_id = Some(key.clone());
        }
        let mut cache = draw_home(
            &mut renderer,
            &mut state,
            Cache::default(),
            &format!("root-{name}-home"),
        );
        state.domains.ui.state.hovered_media_id = None;
        drop(menu::update::poster_menu_update(
            &mut state,
            PosterMenuMessage::Open(key.clone()),
        ));
        // Open the regular menu and move to its last row, just like a viewer.
        if state.interface_mode.is_tenfoot() {
            use crate::domains::ui::views::tenfoot::home::{
                TenFootHomeMessage, menu_selection, update_tenfoot_home,
            };
            for _ in 1..MenuButton::TENFOOT_ACTIONS.len() {
                drop(update_tenfoot_home(
                    &mut state,
                    TenFootHomeMessage::Move(SpatialDirection::Down),
                ));
            }
            assert_eq!(menu_selection(&state), MenuButton::Connections);
        } else {
            drop(menu::update::poster_menu_update(
                &mut state,
                PosterMenuMessage::Select(key.clone(), MenuButton::Connections),
            ));
        }
        assert_eq!(
            state.domains.ui.state.poster_menu_open.as_ref(),
            Some(&key)
        );
        cache = draw_home(
            &mut renderer,
            &mut state,
            cache,
            &format!("root-{name}-home-turn"),
        );
        let result = menu::update::poster_menu_update(
            &mut state,
            PosterMenuMessage::ButtonClicked(key, MenuButton::Connections),
        );
        let loaded = output(result.task).await;
        drop(update(&mut state, loaded));
        assert_eq!(panel(&state).trail.backdrop, Some(Uuid::from_u128(801)));
        let first = panel(&state).page.sections[0].cards[0].front.start;
        let nonce = panel(&state).nonce;
        let turn = panel(&state).page.sections[0].cards[0].turn.unwrap();
        assert_eq!(panel(&state).trail.focus, turn);
        cache = draw_frame(
            &mut renderer,
            root(&state),
            size,
            cache,
            &format!("root-{name}-films"),
            &[turn, first],
        );
        drop(update(&mut state, Message::Activate));
        let reverse = panel(&state).trail.focus;
        cache = draw_frame(
            &mut renderer,
            root(&state),
            size,
            cache,
            &format!("root-{name}-reverse"),
            &[reverse],
        );
        drop(update(&mut state, Message::Back));
        assert_eq!(panel(&state).trail.focus, turn);
        let details =
            output(update(&mut state, Message::Press(nonce, first)).task).await;
        drop(update(&mut state, details));
        assert_eq!(super::source(&state), Some(ConnectionNode::Work(next)));
        assert_eq!(
            crate::domains::ui::shell_ui::navigation::back_label(&state),
            "Back to Connections"
        );
        assert!(!state.domains.ui.state.connections.active());
        let begin = output(synchronize(&mut state)).await;
        let suggested = output(update(&mut state, begin).task).await;
        drop(update(&mut state, suggested));
        let credit = credits::row(&state).expect("a credit in Details");
        assert_eq!(credit.lead, "Also directed by");
        assert_eq!(credit.films[0].link.media_id, movie());
        cache = draw_frame(
            &mut renderer,
            root(&state),
            size,
            cache,
            &format!("root-{name}-details"),
            &[],
        );
        let second = output(update(&mut state, Message::Start).task).await;
        drop(update(&mut state, second));
        assert_eq!(panel(&state).trail.backdrop, Some(Uuid::from_u128(802)));
        cache = draw_frame(
            &mut renderer,
            root(&state),
            size,
            cache,
            &format!("root-{name}-credits"),
            &[panel(&state).trail.focus],
        );
        drop(update(&mut state, Message::Back));
        assert!(!state.domains.ui.state.connections.active());
        assert_ne!(state.domains.ui.state.navigation.caller(), original);
        let returning = crate::domains::ui::update::update_ui(
            &mut state,
            UiMessage::Shell(UiShellMessage::NavigateBack),
        );
        let fresh = output(returning.task).await;
        drop(update(&mut state, fresh));
        assert_eq!(panel(&state).page.title, "Arrival");
        assert!(!back_returns_here(&state));
        assert_eq!(panel(&state).trail.focus, first);
        assert_eq!(panel(&state).trail.backdrop, Some(Uuid::from_u128(801)));
        cache = draw_frame(
            &mut renderer,
            root(&state),
            size,
            cache,
            &format!("root-{name}-restored"),
            &[first],
        );
        drop(update(&mut state, Message::Back));
        assert_eq!(state.domains.ui.state.navigation.caller(), original);
        assert!(!state.domains.ui.state.connections.active());
        draw_home(
            &mut renderer,
            &mut state,
            cache,
            &format!("root-{name}-return"),
        );
        server.join().unwrap();

        // A new read has no permission to keep showing the previous answers.
        let visit = poster_with_art(
            &state,
            movie(),
            Some(Uuid::from_u128(701)),
            Some(Uuid::from_u128(801)),
        );
        drop(update(&mut state, visit));
        let n = panel(&state).nonce;
        assert!(panel(&state).loading);
        assert!(!panel(&state).show_artwork());
        let cache = draw_frame(
            &mut renderer,
            root(&state),
            size,
            Cache::default(),
            &format!("root-{name}-loading"),
            &[],
        );
        drop(update(&mut state, Message::Loaded(n, None, false)));
        assert!(!panel(&state).show_artwork());
        assert!(panel(&state).page.sections.is_empty());
        draw_frame(
            &mut renderer,
            root(&state),
            size,
            cache,
            &format!("root-{name}-unavailable"),
            &[panel(&state).trail.focus],
        );
        drop(update(&mut state, Message::Back));
        assert!(!state.domains.ui.state.connections.active());
    }
}

// Use the collection's own retained member projection on both sides of the
// shortcut. The last two members deliberately have no local cover.
#[tokio::test]
#[ignore = "collection, header and sidebar with software Vulkan"]
async fn patterns_begin_at_an_open_collection() {
    use crate::domains::ui::{
        collections,
        shell_ui::Scope,
        tabs::{CollectionDetailLoadState, CollectionsLoadState, TabState},
    };
    super::load_fonts();
    let mut renderer = <iced::Renderer as Headless>::new(
        iced::Font::with_name("Inter"),
        iced::Pixels(16.),
        None,
    )
    .await
    .unwrap();
    let (mut state, id, movies) =
        collections::hydration::tests::fixture(8).await;
    state.domains.auth.state.user_permissions =
        Some(state.api_service.fetch_my_permissions().await.unwrap());
    state.domains.ui.state.scope = Scope::Collections;
    state.tab_manager.set_active_tab(TabId::Collections);
    state.domains.settings.display.reduce_poster_motion = true;
    let window = iced::window::Id::unique();
    state.windows.set(WindowKind::Main, window);
    state.windows.focused = Some(window);
    let mut source = collections::collections_tab(&state).unwrap().workspaces
        [&id]
        .published()
        .unwrap()
        .clone();
    source.detail.summary.title = "After dark".into();
    source.detail.summary.description = None;
    source.detail.summary.item_count = 8;
    for (i, (member, media)) in
        source.members.iter_mut().zip(movies).enumerate()
    {
        let Media::Movie(mut m) = media else {
            unreachable!()
        };
        let (_, title, year, _) = match i {
            6 => ("", "Prisoners", 2013, 0),
            7 => ("", "Sicario", 2015, 0),
            _ => TITLES[i + 1],
        };
        member.title = title.into();
        member.subtitle = Some(year.to_string());
        m.title = member.title.clone().into();
        m.details.title = member.title.clone();
        m.details.release_date = Some(format!("{year}-01-01"));
        m.details.primary_poster_iid =
            (i < 6).then(|| Uuid::from_u128(702 + i as u128));
        m.details.primary_backdrop_iid =
            (i < 6).then(|| Uuid::from_u128(802 + i as u128));
        let library = m.library_id;
        state
            .domains
            .library
            .state
            .repo_accessor
            .upsert(Media::Movie(m), &library)
            .unwrap();
    }
    source.detail.items_preview.clone_from(&source.members);
    let Some(TabState::Collections(tab)) =
        state.tab_manager.get_tab_mut(TabId::Collections)
    else {
        unreachable!()
    };
    tab.load_state = CollectionsLoadState::Loaded;
    tab.summaries = vec![source.detail.summary.clone()];
    tab.detail_states
        .insert(id, CollectionDetailLoadState::Loaded(source.detail.clone()));
    tab.workspaces
        .get_mut(&id)
        .unwrap()
        .observe(source)
        .unwrap();
    for (name, mode, size) in [
        ("desk", InterfaceMode::Desktop, Size::new(1440., 900.)),
        ("remote", InterfaceMode::TenFoot, Size::new(1280., 720.)),
    ] {
        state.interface_mode = mode;
        state.window_size = size;
        seed(&state);
        use crate::domains::ui::views::tenfoot::{
            collections as remote, components::navigation as nav,
        };
        let shortcut =
            nav::key("collection-controls", id.to_string(), "connections");
        if state.interface_mode.is_tenfoot() {
            tenfoot::synchronize_controller(&mut state);
            state.domains.ui.state.tenfoot_shell.header_focus = None;
            drop(nav::prepare(&mut state));
            let back = nav::key("collection-controls", id.to_string(), "back");
            assert!(state.domains.ui.state.tenfoot_library.focus.focus(back));
            drop(remote::input(
                &mut state,
                SpatialAction::Move(SpatialDirection::Right),
            ));
            assert_eq!(
                state.domains.ui.state.tenfoot_library.focus.focused(),
                Some(&shortcut)
            );
        }
        input_focus::synchronize(&mut state);
        let before = state.domains.ui.state.navigation.caller();
        let cache = draw_frame(
            &mut renderer,
            root(&state),
            size,
            Cache::default(),
            &format!("root-{name}-collection"),
            &[],
        );
        if state.interface_mode.is_tenfoot() {
            drop(remote::input(&mut state, SpatialAction::Activate));
        } else {
            drop(update(&mut state, Message::Start));
        }
        let nonce = panel(&state).nonce;
        let root_node = ConnectionNode::Collection(id.0);
        assert_eq!(panel(&state).trail.request.source, root_node);
        let mut page = shelf_pattern(Some(true));
        page.authority = authority(&state).unwrap();
        let group = &mut page.groups[0];
        group.interest.as_mut().unwrap().expected = page.authority.clone();
        for action in group.actions.iter_mut().chain(page.actions.iter_mut()) {
            action.request.source = root_node;
        }
        group.items[0].open.as_mut().unwrap().library_id =
            state.content_access.as_ref().unwrap().permitted_library_ids[0].0;
        drop(update(
            &mut state,
            Message::Loaded(nonce, Some(Box::new(page)), false),
        ));
        assert_eq!(panel(&state).page.title, "After dark");
        draw_frame(
            &mut renderer,
            root(&state),
            size,
            cache,
            &format!("root-{name}-patterns"),
            &[panel(&state).trail.focus],
        );
        drop(update(&mut state, Message::Back));
        assert_eq!(state.domains.ui.state.navigation.caller(), before);
        assert!(!state.domains.ui.state.connections.active());
        if state.interface_mode.is_tenfoot() {
            assert_eq!(
                state.domains.ui.state.tenfoot_library.focus.focused(),
                Some(&shortcut)
            );
            assert!(
                state.domains.ui.state.tenfoot_shell.header_focus.is_none()
            );
            drop(update(
                &mut state,
                Message::FromCollection(before, Uuid::new_v4()),
            ));
            assert!(!state.domains.ui.state.connections.active());
        }
    }
}
