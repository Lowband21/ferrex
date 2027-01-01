//! Build the real desktop shell around an isolated, signed-in catalog. These
//! fixtures contain no media from the operating server.
mod placements;
use super::*;
use crate::domains::ui::{
    home_rows::{geometry, runtime},
    tabs::TabId,
    windows::WindowKind,
};
use iced::{Size, advanced::renderer::Headless};

pub(super) async fn fixture(music: bool) -> Box<State> {
    home_fixture(music, false).await
}

async fn home_fixture(music: bool, empty_continue: bool) -> Box<State> {
    let (mut state, server) = runtime::layout::tests::fixture_transport(
        |home| {
            home.rows.truncate(1);
            let row = &mut home.rows[0];
            if empty_continue {
                use ferrex_core::api::types::home::{
                    HomeRowKind, HomeRowState,
                };
                row.title = "Continue watching".into();
                row.kind = HomeRowKind::ContinueWatching;
                row.row_key = "continue_watching".into();
                row.collection_id = None;
                row.definition_revision = None;
                row.items.clear();
                row.state = HomeRowState::Empty;
                return;
            }
            row.title = "Recently added movies".into();
            row.items.truncate(1);
            row.items[0].title = "The North Wind".into();
        },
        vec![],
    )
    .await;
    server.join().unwrap();
    state.interface_mode = crate::state::InterfaceMode::Desktop;
    state.window_size = Size::new(1440., 900.);
    state.domains.settings.display.reduce_poster_motion = true;
    state
        .windows
        .set(WindowKind::Main, iced::window::Id::unique());
    state.windows.focused = state.windows.get(WindowKind::Main);
    state.tab_manager.get_or_create_tab(TabId::Home);
    state.tab_manager.set_active_tab(TabId::Home);
    let access = state.content_access.as_ref().unwrap().clone();
    state
        .companion_api
        .publish_content_access(Some(access.clone()));
    let account = access.account_id;
    let connection = state.companion_api.catalog_connection(account).unwrap();
    let grant = connection.grant().unwrap();
    let family = if music { "music" } else { "mixed_video" };
    let name = if music { "My Music" } else { "Anime" };
    let value = serde_json::json!({
        "status":"success", "data": {"version":"1",
            "scope": {
                "account_id":account,"server_id":access.server_id,
                "policy_revision":access.policy_revision,"corpus_revision":access.corpus_revision
            },
            "value": {
                "access":access.snapshot(),
                "controls":{"create":false,"scan":false,"owned":[],
                    "anime_profiles":[],"artwork_filter":true,"video_watch":true,"recording_shelves":true},
                "libraries":[{"id":grant.permitted_libraries[0],"name":name,
                    "private":false,"enabled":true,"family":family}]
            }
        }
    });
    let answer = CatalogCall::directory(&grant)
        .unwrap()
        .decode(&grant, 1, 200, None, &serde_json::to_vec(&value).unwrap())
        .expect(family);
    let CatalogData::Directory(session) = answer.data else {
        panic!()
    };
    let authority = ContentTaskAuthority::capture(&state).unwrap();
    let mut s = Surface::new(authority, connection, grant);
    s.folders = session.libraries(&s.grant).unwrap();
    s.controls = session.controls(&s.grant).unwrap();
    s.session = Some(session);
    state.catalog.surface = Some(s);
    assert!(active(&state).is_some());
    runtime::initialize(&mut state);
    state
}

const MUSIC: [(&str, &str); 10] = [
    ("After the Rain", "Sylvia Stone"),
    ("Airwaves", "The Heywood Trio"),
    ("All the Animals in the Atlas", "The Bellwethers"),
    ("Blue Lantern", "Westport"),
    ("Cloud Hall", "Rin Soto"),
    ("Dusk at Ebb Point", "Neon Trails"),
    ("Early Hours", "Olivia Hatch"),
    ("Far from the Airport", "Daylight Drive"),
    ("Glass Engine", "Loose Thread"),
    ("Hillside Stories", "Ava Woods"),
];
const ANIME: [&str; 10] = [
    "Beacon of Winter",
    "Forty Minutes to Dawn",
    "Hare Station",
    "Ink and Echoes",
    "Little June",
    "Midnight Aviators",
    "Nine Lives",
    "Old Sky Observatory",
    "Starfall Harbor",
    "The Last Courier of Crescent City",
];
pub(super) fn title(music: bool, n: usize) -> CatalogTitle {
    let i = n % MUSIC.len();
    let target = CatalogTarget {
        library: Uuid::from_u128(5).to_string(),
        item: Uuid::from_u128(1000 + n as u128).to_string(),
    };
    let cover_path = (n != 4).then(|| {
        format!(
            "/api/v1/catalog/{}/{}/artwork/cover/1",
            target.library, target.item
        )
    });
    let kind = if music {
        "music.release"
    } else if i % 3 == 1 {
        "film.movie"
    } else {
        "tv.series"
    };
    let name = if music { MUSIC[i].0 } else { ANIME[i] };
    CatalogTitle {
        target,
        kind: kind.into(),
        revision: 1,
        available: true,
        title: if n < 10 {
            name.to_owned()
        } else {
            format!("{name} · {}", n / 10 + 1)
        },
        byline: music.then(|| format!("{} · {}", MUSIC[i].1, 2016 + i)),
        gap_from: None,
        cover_path,
    }
}

fn shelf(music: bool) -> CatalogShelf {
    CatalogShelf {
        key: if music { "albums" } else { "anime" }.into(),
        label: if music {
            "Recently added albums"
        } else {
            "Recently added anime"
        }
        .into(),
        titles: (0..10).map(|n| title(music, n)).collect(),
        cards: Vec::new(),
    }
}

fn progress_shelf(music: bool) -> CatalogShelf {
    use ferrex_core::api::types::catalog::{ArtSlot, ArtworkInfo};
    let songs = [
        "Wind in the Reeds",
        "Static Lines",
        "Coast to Coast",
        "The Rising Light",
    ];
    let episodes = [
        "The Turning Tide",
        "A Quiet Day",
        "The Last Crossing",
        "The Road Home",
    ];
    let mut titles = Vec::new();
    let mut cards = Vec::new();
    for i in 0..4 {
        let mut t = title(music, 100 + i);
        t.kind = if music {
            "music.recording"
        } else {
            "tv.episode"
        }
        .into();
        t.title = if music { songs[i] } else { episodes[i] }.into();
        let mut c = CatalogCard::default();
        if music {
            c.artist = Some(MUSIC[i].1.into());
            c.album = Some(MUSIC[i].0.into());
            c.position_ms = Some(124_000 - i as u64 * 30_000);
            c.duration_ms = Some(247_000);
        } else {
            c.series = Some(ANIME[i].into());
            c.season = Some(1);
            c.episode = Some((4 + i).to_string());
            c.position_ms = Some(403_000 + i as u64 * 234_000);
            c.duration_ms = Some(1_440_000);
            if i != 2 {
                c.still = Some(ArtworkInfo {
                    slot: ArtSlot::Thumbnail,
                    width: 512,
                    height: 288,
                    revision: 1,
                });
            }
        }
        titles.push(t);
        cards.push(c);
    }
    CatalogShelf {
        key: if music { "listening" } else { "watching" }.into(),
        label: if music {
            "Resume listening"
        } else {
            "Continue anime"
        }
        .into(),
        titles,
        cards,
    }
}

#[tokio::test]
async fn finish_on_home_is_single_target_deduplicated_and_bound_to_the_login() {
    for music in [true, false] {
        let mut state = home_fixture(music, true).await;
        feed::install_for_test(
            &mut state,
            vec![progress_shelf(music)],
            Default::default(),
        );
        runtime::initialize(&mut state);
        let id = feed::current(&state).unwrap().0;
        let finish = || Message::Feed(id, feed::Event::Finish(0, 0));
        let first = update(&mut state, finish());
        assert_eq!(
            iced_runtime::task::into_stream(first.task).is_some(),
            !music
        );
        let again = update(&mut state, finish());
        assert!(iced_runtime::task::into_stream(again.task).is_none());
        drop(update(
            &mut state,
            Message::Feed(Uuid::new_v4(), feed::Event::Finished(Ok(()))),
        ));
        assert!(!state.catalog.feed.fetching);
        assert!(!visible(&state));
    }
}

#[tokio::test]
async fn home_progress_uses_the_wide_television_layout_and_opens_its_own_title()
{
    for music in [false, true] {
        let mut state = home_fixture(music, true).await;
        let row = progress_shelf(music);
        let expected = row.titles[0].target.clone();
        feed::install_for_test(
            &mut state,
            vec![row, shelf(music)],
            Default::default(),
        );
        runtime::initialize(&mut state);
        let rows = runtime::specs(&state);
        assert_eq!(rows.len(), 2);
        let standard = super::super::home_rows::view::layout_card_geometry(
            &state,
            ViewMode::Wide,
        );
        assert_eq!(rows[0].geometry.card_width, standard.card_width);
        assert_eq!(rows[0].geometry.card_height, standard.card_height);
        assert!(rows[1].geometry.card_width < standard.card_width);
        let id = feed::current(&state).unwrap().0;
        let command = {
            let card =
                home_card(&state, 0, 0, rows[0].key.carousel.clone()).unwrap();
            let mut sim = iced_test::Simulator::with_size(
                iced::Settings::default(),
                Size::new(standard.card_width, standard.card_height),
                card,
            );
            assert_eq!(sim.find("Finish").is_ok(), !music);
            sim.click(iced_test::selector::id(format!(
                "catalog-home-{id}-0-0-details"
            )))
            .unwrap();
            sim.into_messages()
                .find_map(|msg| {
                    if let UiMessage::Catalog(m) = msg {
                        Some(m)
                    } else {
                        None
                    }
                })
                .unwrap()
        };
        drop(update(&mut state, command));
        let s = state.catalog.surface.as_ref().unwrap();
        assert!(
            matches!(&s.nav.visit().route,CatalogRoute::Detail{library,item}
            if *library==expected.library && *item==expected.item)
        );
        assert!(s.play_on_open.is_none());
    }
}

#[tokio::test]
async fn only_music_or_anime_starts_on_its_own_shelf_without_the_empty_movie_prompt()
 {
    for music in [true, false] {
        let mut state = home_fixture(music, true).await;
        assert!(catalog_only_home(&state));
        assert!(runtime::layout::snapshot(&state).is_some());
        assert!(runtime::specs(&state).is_empty());
        feed::install_for_test(&mut state, vec![], Default::default());
        assert!(empty_home(&state).is_some());
        let mut index =
            state.catalog.surface.as_ref().unwrap().folders[0].clone();
        index.id = Uuid::from_u128(1009).to_string();
        index.family = "movies".into();
        state.catalog.surface.as_mut().unwrap().folders.push(index);
        assert_eq!(runtime::specs(&state).len(), 1);
        assert!(empty_home(&state).is_none());
        state.catalog.surface.as_mut().unwrap().folders.pop();
        feed::install_for_test(
            &mut state,
            vec![shelf(music)],
            Default::default(),
        );
        runtime::initialize(&mut state);
        let rows = runtime::specs(&state);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].title, shelf(music).label);
        assert!(rows[0].kind.is_none());
        assert!(
            home_card(&state, 0, 0, rows[0].key.carousel.clone()).is_some()
        );
    }
}

#[tokio::test]
async fn music_uses_the_selected_library_and_keeps_the_default_home_geometry() {
    let mut state = fixture(true).await;
    let before = geometry::sections(&state, &runtime::specs(&state));
    drop(feed::sync(&mut state));
    assert!(!state.catalog.feed.fetching);
    assert!(home_rows(&state).is_empty());
    assert_eq!(geometry::sections(&state, &runtime::specs(&state)), before);
    browse(&mut state, true);
    assert_eq!(state.catalog.surface.as_ref().unwrap().shelf, "albums");
    let toolbar = desktop::toolbar(&state).unwrap();
    assert!(toolbar.music);
    assert_eq!(toolbar.section, Some("Explore"));
    assert_eq!(
        toolbar
            .music_tabs
            .iter()
            .map(|(id, _, _, checked, _)| (*id, *checked))
            .collect::<Vec<_>>(),
        vec![
            ("albums", true),
            ("artists", false),
            ("songs", false),
            ("videos", false)
        ]
    );
    let surface = state.catalog.surface.as_ref().unwrap();
    let layout = surface.card_layout(&state);
    assert_eq!(layout.poster_width, layout.poster_height);
    state.catalog.surface.as_mut().unwrap().shelf = "videos";
    let layout = state.catalog.surface.as_ref().unwrap().card_layout(&state);
    assert!(
        (layout.poster_width / layout.poster_height - 16. / 9.).abs() < 0.001
    );
}

#[tokio::test]
async fn delayed_shelves_leave_the_original_home_and_its_scroll_positions_intact()
 {
    for music in [true, false] {
        let mut state = fixture(music).await;
        let expected = runtime::specs(&state);
        assert_eq!(expected.len(), 1);
        let first = geometry::sections(&state, &expected);
        let shelf = shelf(music);
        feed::install_for_test(&mut state, vec![shelf], Default::default());
        let specs = runtime::specs(&state);
        assert_eq!(specs.len(), 2);
        let sections = geometry::sections(&state, &specs);
        assert_eq!(sections[..1], first);
        assert_eq!(specs[1].total, 10);
        runtime::initialize(&mut state);
        assert!(
            state
                .domains
                .ui
                .state
                .carousel_registry
                .get(&specs[1].key.carousel)
                .is_some()
        );
        assert!(
            feed::home_card(&state, 0, 9, specs[1].key.carousel.clone())
                .is_some()
        );
        let id = feed::current(&state).unwrap().0;
        state.domains.ui.state.scope = Scope::BrowseAll;
        drop(feed::sync(&mut state));
        assert!(home_rows(&state).is_empty());
        state.domains.ui.state.scope = Scope::Home;
        drop(feed::sync(&mut state));
        assert_eq!(home_rows(&state).len(), usize::from(!music));
        drop(update(
            &mut state,
            Message::Feed(id, feed::Event::Open(0, 3)),
        ));
        assert!(!visible(&state), "retired Home must not reopen an item");
        state.content_access = None;
        drop(feed::sync(&mut state));
        assert!(home_rows(&state).is_empty());
    }
}

// Original, synthetic high-contrast art makes incorrect crops, reordering
// and stale texture substitutions obvious in a captured grid.
fn cover(index: usize, portrait: bool) -> image::Handle {
    artwork_sample(index, 320, if portrait { 480 } else { 320 })
}

fn artwork_sample(index: usize, w: u32, h: u32) -> image::Handle {
    let (sky, sun, land): ([u8; 3], [u8; 3], [u8; 3]) = [
        ([230, 170, 93], [254, 225, 165], [51, 43, 62]),
        ([57, 151, 159], [193, 226, 219], [17, 54, 66]),
        ([214, 93, 101], [248, 176, 109], [70, 35, 81]),
        ([38, 53, 110], [149, 193, 242], [14, 27, 60]),
        ([105, 71, 148], [195, 157, 229], [50, 31, 68]),
        ([176, 198, 176], [243, 238, 210], [40, 82, 76]),
    ][index % 6];
    let phase = index as f32 * 1.75;
    let art = ::image::RgbaImage::from_fn(w, h, |x, y| {
        let (x, y) = (x as f32 / w as f32, y as f32 / h as f32);
        let d = ((x - 0.5 - phase.cos() * 0.2).powi(2)
            + ((y - 0.38) * h as f32 / w as f32).powi(2))
        .sqrt();
        let mut color = if d < 0.21 + 0.07 * phase.sin() {
            sun
        } else {
            sky
        };
        for layer in 0..4 {
            let elevation = layer as f32 * 0.105;
            if y > 0.53
                + elevation
                + (phase + x * (6. + elevation * 13.) + layer as f32).sin()
                    * 0.083
                + (x * 14. - phase).sin() * 0.042
            {
                let blend = 0.52 - elevation * 1.55;
                color = std::array::from_fn(|k| {
                    (land[k] as f32 * (1. - blend) + sky[k] as f32 * blend)
                        as u8
                });
            }
        }
        ::image::Rgba([color[0], color[1], color[2], 255])
    });
    image::Handle::from_rgba(w, h, art.into_raw())
}

fn pictures(titles: &[CatalogTitle]) -> HashMap<String, image::Handle> {
    titles
        .iter()
        .enumerate()
        .filter_map(|(i, t)| {
            Some((
                t.cover_path.clone()?,
                cover(i, !t.kind.starts_with("music.")),
            ))
        })
        .collect()
}

pub(super) fn draw(
    renderer: &mut iced::Renderer,
    state: &mut State,
    path: &std::path::Path,
) {
    draw_at(renderer, state, path, Pointer::Idle)
}

enum Pointer {
    Idle,
    Jump(iced::Point),
    Hint(iced::Point),
}

/// Point at the actual control and advance the redraw clock past the
/// tooltip delay, without holding the running decoder or blocking input.
pub(super) fn draw_hint(
    renderer: &mut iced::Renderer,
    state: &mut State,
    path: &std::path::Path,
    id: &'static str,
) {
    let window = state.windows.get(WindowKind::Main).unwrap();
    let position = {
        use iced::advanced::widget::{Id, Operation, operation};
        use iced_test::Selector;
        let mut ui = iced_runtime::UserInterface::build(
            crate::view::view(state, window),
            state.window_size,
            iced_runtime::user_interface::Cache::default(),
            renderer,
        );
        let target = Id::new(id);
        let mut finder = target.find();
        ui.operate(renderer, &mut operation::black_box(&mut finder));
        let operation::Outcome::Some(control) = finder.finish() else {
            panic!("missing {id}")
        };
        let bounds =
            control.unwrap().visible_bounds().expect("visible control");
        assert!(
            bounds.height > 0.
                && bounds.width > 0.
                && bounds.y + bounds.height <= state.window_size.height + 1.,
            "{id} {bounds:?}"
        );
        bounds.center()
    };
    draw_at(renderer, state, path, Pointer::Hint(position))
}

fn draw_at(
    renderer: &mut iced::Renderer,
    state: &mut State,
    path: &std::path::Path,
    action: Pointer,
) {
    let (pointer, delay) = match action {
        Pointer::Idle => (None, std::time::Duration::ZERO),
        Pointer::Jump(p) => (Some(p), std::time::Duration::ZERO),
        Pointer::Hint(p) => (Some(p), std::time::Duration::from_secs(1)),
    };
    use super::super::{
        library_ui::LibraryUiMessage, theme::MediaServerTheme,
        views::browse_controls,
    };
    use iced::{
        advanced::{clipboard, renderer},
        mouse,
    };
    let cursor =
        pointer.map_or(mouse::Cursor::Unavailable, mouse::Cursor::Available);
    let size = state.window_size;
    let window = state.windows.get(WindowKind::Main).unwrap();
    let mut cache = iced_runtime::user_interface::Cache::default();
    let mut rgba = Vec::new();
    for _ in 0..7 {
        let mut tree = iced_runtime::UserInterface::build(
            crate::view::view(state, window),
            size,
            cache,
            renderer,
        );
        let mut messages = Vec::new();
        if let Some(position) = pointer {
            let _ = tree.update(
                &[iced::Event::Mouse(mouse::Event::CursorMoved { position })],
                cursor,
                renderer,
                &mut clipboard::Null,
                &mut messages,
            );
        }
        let _ = tree.update(
            &[iced::Event::Window(iced::window::Event::RedrawRequested(
                Instant::now() + delay,
            ))],
            cursor,
            renderer,
            &mut clipboard::Null,
            &mut messages,
        );
        tree.draw(
            renderer,
            &MediaServerTheme::theme_for_state(state, Some(window)),
            &renderer::Style {
                text_color: iced::Color::WHITE,
            },
            cursor,
        );
        cache = tree.into_cache();
        rgba = <iced::Renderer as Headless>::screenshot(
            renderer,
            Size::new(size.width as u32, size.height as u32),
            1.,
            iced::Color::BLACK,
        );
        for m in messages {
            if let DomainMessage::Ui(UiMessage::Library(
                LibraryUiMessage::BrowseControls(
                    signal @ browse_controls::Message::Measured(_),
                ),
            )) = m
            {
                drop(browse_controls::update(state, signal));
            }
        }
    }
    if matches!(action, Pointer::Jump(_)) {
        let mut tree = iced_runtime::UserInterface::build(
            crate::view::view(state, window),
            size,
            cache,
            renderer,
        );
        let mut messages = vec![];
        let _ = tree.update(
            &[iced::Event::Mouse(mouse::Event::ButtonPressed(
                mouse::Button::Left,
            ))],
            cursor,
            renderer,
            &mut clipboard::Null,
            &mut messages,
        );
        assert!(messages.iter().any(|m|matches!(m,
            DomainMessage::Ui(UiMessage::Catalog(Message::Jump(_,_,_,stop,_))) if *stop>0
        )),"the right-edge picker must seek this catalog and leave the movie index alone");
    }
    assert!(rgba.chunks_exact(4).any(|p| p[1] > 170));
    let pixels: Vec<_> = rgba
        .chunks_exact(4)
        .flat_map(|p| p[..3].iter().copied())
        .collect();
    ::image::codecs::jpeg::JpegEncoder::new_with_quality(
        std::io::BufWriter::new(std::fs::File::create(path).unwrap()),
        95,
    )
    .encode(
        &pixels,
        size.width as u32,
        size.height as u32,
        ::image::ColorType::Rgb8.into(),
    )
    .unwrap();
}

pub(super) fn browse(state: &mut State, music: bool) {
    let library = LibraryId(Uuid::from_u128(5));
    let _ = choose(state, library).expect("visible catalog");
    let s = state.catalog.surface.as_mut().unwrap();
    let titles = (0..50).map(|n| title(music, n)).collect::<Vec<_>>();
    s.covers = pictures(&titles);
    s.busy = false;
    s.page = Some(CatalogPage {
        library: library.0.to_string(),
        terms: Vec::new(), revision: 1, titles,
        grid: Some(CatalogGrid {
            offset:0, total: 12_410, viewer_revision: Some(4),
            groups:vec![("A".into(),5103),("M".into(),5300),("Z".into(),2007)],
            cards: (0..50).map(|i| {
                let mut card=CatalogCard { year: Some(2016+(i % 10) as i32), ..Default::default() };
                if music {
                    card.artist = Some(MUSIC[i%10].1.into());
                    card.genres = vec!["Indie".into(),"Folk".into()];
                    card.duration_ms = Some(2_406_000);
                    card.quality = Some("FLAC 24-bit".into());
                } else {
                    card.synopsis=Some("A small seaside town wakes to an unexpected arrival. The last train of winter carries a letter sent many years ago.".into());
                    card.quality=Some("1080p".into());
                }
                if i==1 || i==7 {
                    card.position_ms=Some(117_000);
                    card.duration_ms.get_or_insert(1_472_000);
                }
                if i==2 {card.favorite=true;}
                if i==3 {card.finished=true;}
                card
            }).collect(),
        }),
    });
    let page = s.page.take().unwrap();
    drop(desktop::accept(s, page, None));
    drop(desktop::demand(state));
    super::super::views::browse_controls::synchronize(state);
    crate::common::input_focus::synchronize(state);
    assert!(visible(state));
}

#[tokio::test]
#[ignore = "headless WGPU and isolated FERREX_DESIGN_CAPTURE_DIR"]
async fn capture_catalog_desktop() {
    crate::infra::theme::typeface::bring();
    {
        let mut fonts = iced::advanced::graphics::text::font_system()
            .write()
            .unwrap();
        fonts.load_font(lucide_icons::lucide_font_bytes().into());
        fonts.load_font(iced_aw::ICED_AW_FONT_BYTES.into());
    }
    let mut renderer = <iced::Renderer as Headless>::new(
        iced::Font::with_name("Inter"),
        iced::Pixels(16.),
        None,
    )
    .await
    .unwrap();
    let dir = std::path::PathBuf::from(
        std::env::var_os("FERREX_DESIGN_CAPTURE_DIR").unwrap(),
    );
    std::fs::create_dir_all(&dir).unwrap();
    reference_views(&mut renderer, &dir).await;
    for (music, family) in [(true, "music"), (false, "anime")] {
        {
            let mut alone = home_fixture(music, true).await;
            let primary = shelf(music);
            let mut handles = pictures(&primary.titles);
            let continuing = progress_shelf(music);
            handles.extend(pictures(&continuing.titles));
            for (n, (title, card)) in
                continuing.titles.iter().zip(&continuing.cards).enumerate()
            {
                if let Some(frame) = CatalogImage::episode_still(title, card) {
                    handles.insert(frame.path, artwork_sample(n + 1, 512, 288));
                }
            }
            if !music {
                feed::install_for_test(
                    &mut alone,
                    vec![continuing, primary],
                    handles,
                );
            }
            runtime::initialize(&mut alone);
            draw(
                &mut renderer,
                &mut alone,
                &dir.join(format!("{family}-home-alone.jpg")),
            );
        }
        let mut state = fixture(music).await;
        let shelf = shelf(music);
        let handles = pictures(&shelf.titles);
        if !music {
            feed::install_for_test(&mut state, vec![shelf], handles);
        }
        runtime::initialize(&mut state);
        draw(
            &mut renderer,
            &mut state,
            &dir.join(format!("{family}-home.jpg")),
        );
        browse(&mut state, music);
        {
            let s = state.catalog.surface.as_mut().unwrap();
            let mut page = s.page.take().unwrap();
            let grid = page.grid.as_mut().unwrap();
            let counts = if music {
                vec![
                    ("A", 3),
                    ("B", 1),
                    ("C", 1),
                    ("D", 1),
                    ("E", 1),
                    ("F", 1),
                    ("G", 1),
                    ("H", 1),
                ]
            } else {
                vec![
                    ("B", 1),
                    ("F", 1),
                    ("H", 1),
                    ("I", 1),
                    ("L", 1),
                    ("M", 1),
                    ("N", 1),
                    ("O", 1),
                    ("S", 1),
                    ("T", 1),
                ]
            };
            grid.groups = counts
                .into_iter()
                .map(|(c, n)| (c.to_owned(), n))
                .chain([
                    ("U".into(), 3100),
                    ("V".into(), 3100),
                    ("W".into(), 3100),
                    ("Z".into(), 3100),
                ])
                .collect();
            drop(desktop::accept(s, page, None));
        }
        draw(
            &mut renderer,
            &mut state,
            &dir.join(format!("{family}-browse.jpg")),
        );
        draw_at(
            &mut renderer,
            &mut state,
            &dir.join(format!("{family}-jump.jpg")),
            Pointer::Jump(iced::Point::new(1434., 670.)),
        );
        desktop::example(&mut state, music);
        draw(
            &mut renderer,
            &mut state,
            &dir.join(format!("{family}-filters.jpg")),
        );
        state.domains.ui.state.library_surfaces.browse_controls.menu = None;
        desktop::begin_filters(&mut state, false);
        if music {
            for (shelf, kind) in
                [("artists", "music.artist"), ("videos", "music.recording")]
            {
                let surface = state.catalog.surface.as_mut().unwrap();
                surface.shelf = shelf;
                let page = surface.page.as_mut().unwrap();
                let cards = &mut page.grid.as_mut().unwrap().cards;
                for (index, title) in page.titles.iter_mut().enumerate() {
                    title.kind = kind.into();
                    let card = &mut cards[index];
                    card.video = shelf == "videos";
                    if card.video {
                        card.still = Some(ferrex_core::api::types::catalog::ArtworkInfo {
                            revision: 1,
                            width: 512,
                            height: 288,
                            slot: ferrex_core::api::types::catalog::ArtSlot::Thumbnail,
                        });
                        let still =
                            CatalogImage::video_still(title, card).unwrap();
                        surface.covers.insert(
                            still.path,
                            artwork_sample(index + 3, 512, 288),
                        );
                    } else {
                        card.artist = None;
                        card.year = None;
                    }
                    let (album, artist) = MUSIC[index % MUSIC.len()];
                    title.title =
                        if shelf == "artists" { artist } else { album }.into();
                    title.byline =
                        (shelf != "artists").then(|| artist.to_owned());
                }
                draw(
                    &mut renderer,
                    &mut state,
                    &dir.join(format!("music-{shelf}.jpg")),
                );
            }
        } else {
            state.catalog.surface.as_mut().unwrap().mode = ViewMode::Wide;
            draw(
                &mut renderer,
                &mut state,
                &dir.join(format!("{family}-wide.jpg")),
            );
        }
        let s = state.catalog.surface.as_mut().unwrap();
        s.mode = ViewMode::Posters;
        if music {
            s.shelf = "songs";
            let page = s.page.as_mut().unwrap();
            for (i, t) in page.titles.iter_mut().enumerate() {
                t.kind = "music.recording".into();
                let card = &mut page.grid.as_mut().unwrap().cards[i];
                card.video = false;
                card.still = None;
                card.artist = Some(MUSIC[i % MUSIC.len()].1.into());
                card.album = Some(MUSIC[(i + 3) % 10].0.into());
                card.duration_ms = Some(198_000 + 12_730 * i as u64);
            }
            draw(&mut renderer, &mut state, &dir.join("music-list.jpg"));
        }
        state.window_size = Size::new(900., 680.);
        state.domains.ui.state.library_surfaces.browse_controls.menu =
            Some(super::super::views::browse_controls::Menu::Section);
        draw(
            &mut renderer,
            &mut state,
            &dir.join(format!("{family}-compact.jpg")),
        );
        state.domains.ui.state.library_surfaces.browse_controls.menu = None;
        if music {
            state.window_size = Size::new(1440., 900.);
            playlist(&mut state);
            draw(&mut renderer, &mut state, &dir.join("playlist.jpg"));
            drop(playlists::act(
                state.catalog.surface.as_mut().unwrap(),
                ListInput::Arrange(3),
            ));
            draw(
                &mut renderer,
                &mut state,
                &dir.join("playlist-position.jpg"),
            );
            drop(playlists::act(
                state.catalog.surface.as_mut().unwrap(),
                ListInput::Back,
            ));
            state.catalog.surface.as_mut().unwrap().lists.picked = Some(2);
            draw(&mut renderer, &mut state, &dir.join("playlist-choice.jpg"));
            state.catalog.surface.as_mut().unwrap().lists.picked = None;
            state.catalog.surface.as_mut().unwrap().lists.selected = None;
            draw(&mut renderer, &mut state, &dir.join("playlists.jpg"));
            let s = state.catalog.surface.as_mut().unwrap();
            drop(playlists::act(s, ListInput::Edit));
            drop(playlists::act(s, ListInput::Name("New discoveries".into())));
            drop(playlists::act(s, ListInput::Mode(true)));
            drop(playlists::act(s, ListInput::Source("genres")));
            drop(playlists::act(s, ListInput::Match("Indie".into())));
            drop(playlists::act(s, ListInput::Unplayed));
            draw(&mut renderer, &mut state, &dir.join("playlist-rules.jpg"));
        } else {
            state.window_size = Size::new(1440., 900.);
            playlist(&mut state);
            let s = state.catalog.surface.as_mut().unwrap();
            s.lists.selected.as_mut().unwrap().access = None;
            draw(&mut renderer, &mut state, &dir.join("anime-playlist.jpg"));
        }
        let mut state = fixture(music).await;
        searching(&mut state, music);
        draw(
            &mut renderer,
            &mut state,
            &dir.join(format!("{family}-search.jpg")),
        );
    }
    for (i, kind) in [
        "music.release",
        "music.artist",
        "music.recording",
        "tv.series",
        "tv.episode",
        "film.movie",
        "tv.season",
        "music.recording-video",
    ]
    .into_iter()
    .enumerate()
    {
        let mut state = view::detail::tests::sample(kind);
        state
            .windows
            .set(WindowKind::Main, iced::window::Id::unique());
        state.windows.focused = state.windows.get(WindowKind::Main);
        state.domains.settings.display.reduce_poster_motion = true;
        let s = state.catalog.surface.as_mut().unwrap();
        let titles = s
            .detail
            .iter()
            .map(|d| &d.summary)
            .chain(s.inline.titles().map(|(t, _)| t))
            .cloned()
            .collect::<Vec<_>>();
        s.covers = titles
            .iter()
            .enumerate()
            .filter_map(|(n, t)| {
                Some((
                    t.cover_path.clone()?,
                    cover(i + n, !kind.starts_with("music.")),
                ))
            })
            .collect();
        if matches!(kind, "tv.series" | "tv.season" | "tv.episode") {
            let frames = s
                .inline
                .titles()
                .enumerate()
                .filter_map(|(at, (t, card))| {
                    let shot = CatalogImage::episode_still(t, card?)?;
                    Some((shot.path, artwork_sample(at + 1, 512, 288)))
                })
                .collect::<Vec<_>>();
            assert_eq!(frames.len(), 5);
            s.covers.extend(frames);
            assert_eq!(
                s.inline
                    .titles()
                    .filter(|(t, card)| s.still(t, *card).is_some())
                    .count(),
                5
            );
        }
        if kind == "tv.episode" {
            let shot =
                artwork::Picture::scene(s.detail.as_ref().unwrap()).unwrap();
            assert_eq!(shot.slot, "thumbnail");
            s.covers
                .insert(shot.path.clone(), artwork_sample(3, 512, 288));
        }
        super::super::views::browse_controls::synchronize(&mut state);
        crate::common::input_focus::synchronize(&mut state);
        assert!(desktop::contextual(&state));
        draw(&mut renderer, &mut state, &dir.join(format!("{kind}.jpg")));
        if kind == "tv.episode" {
            view::detail::tests::only_episode_poster(&mut state);
            draw(&mut renderer, &mut state, &dir.join("episode-poster.jpg"));
        }
        if kind == "tv.series" {
            let s = state.catalog.surface.as_mut().unwrap();
            drop(watch::act(s, watch::Input::Choose));
            assert!(matches!(s.watch, watch::Panel::Choice));
            draw(&mut renderer, &mut state, &dir.join("series-watched.jpg"));
            let s = state.catalog.surface.as_mut().unwrap();
            drop(watch::act(s, watch::Input::Close));
            assert!(!s.watch.visible());
        }
        if kind == "music.release" {
            let s = state.catalog.surface.as_mut().unwrap();
            s.detail.as_mut().unwrap().overview.as_mut().unwrap().listening=Some(serde_json::from_value(serde_json::json!({
                "item":Uuid::from_u128(12),"title":"Beacon","position":1,"revision":27,"position_ms":61000
            })).unwrap());
            draw(&mut renderer, &mut state, &dir.join("album-resume.jpg"));
            let s = state.catalog.surface.as_mut().unwrap();
            s.detail
                .as_mut()
                .unwrap()
                .overview
                .as_mut()
                .unwrap()
                .listening = None;
            drop(cover_editor::act(s, cover_editor::Input::Show));
            let visit = s.token();
            let options = MusicCovers {
                source: MusicCoverSource::Manual,
                hint: None,
                candidates: Vec::new(),
            };
            drop(
                update(
                    &mut state,
                    Message::EditCover(
                        visit,
                        Arc::new(cover_editor::Event::Options(Ok(options))),
                    ),
                )
                .task,
            );
            let s = state.catalog.surface.as_mut().unwrap();
            drop(cover_editor::act(s, cover_editor::Input::Pick));
            let visit = s.token();
            let file = super::super::artwork::files::LocalImage {
                id: Uuid::new_v4(),
                bytes: Arc::default(),
                preview: cover(3, false),
            };
            drop(
                update(
                    &mut state,
                    Message::EditCover(
                        visit,
                        Arc::new(cover_editor::Event::Picked(Ok(Some(file)))),
                    ),
                )
                .task,
            );
            assert!(state.catalog.surface.as_ref().unwrap().editor.visible);
            draw(&mut renderer, &mut state, &dir.join("music-covers.jpg"));
            let s = state.catalog.surface.as_mut().unwrap();
            drop(cover_editor::act(s, cover_editor::Input::Cancel));
            let path = s.detail.as_mut().unwrap().summary.cover_path.take();
            drop(cover_editor::act(s, cover_editor::Input::Show));
            let visit = s.token();
            let options = MusicCovers {
                source: MusicCoverSource::Missing,
                hint: Some(MusicCoverHint::NeedsRelease),
                candidates: Vec::new(),
            };
            drop(
                update(
                    &mut state,
                    Message::EditCover(
                        visit,
                        Arc::new(cover_editor::Event::Options(Ok(options))),
                    ),
                )
                .task,
            );
            assert_eq!(
                state.catalog.surface.as_ref().unwrap().editor.hint(),
                Some(MusicCoverHint::NeedsRelease)
            );
            draw(&mut renderer, &mut state, &dir.join("missing-cover.jpg"));
            let s = state.catalog.surface.as_mut().unwrap();
            drop(cover_editor::act(s, cover_editor::Input::Cancel));
            s.detail.as_mut().unwrap().summary.cover_path = path;
        }
        if kind == "music.recording" {
            let s = state.catalog.surface.as_mut().unwrap();
            let current = s.detail.as_ref().unwrap().summary.clone();
            let mut queue = vec![current.clone()];
            queue.extend((0..30).map(|i| {
                let mut row = title(true, i);
                row.target.library = current.target.library.clone();
                row.target.item = Uuid::from_u128(4000 + i as u128).to_string();
                row.kind = current.kind.clone();
                row.cover_path = row.cover_path.map(|_| {
                    format!(
                        "/api/v1/catalog/{}/{}/artwork/cover/1",
                        row.target.library, row.target.item
                    )
                });
                row.byline = Some(format!(
                    "{}:{:02} · {}",
                    2 + (i % 4),
                    (i * 13 + 25) % 60,
                    MUSIC[i % MUSIC.len()].1
                ));
                row
            }));
            let queue_art = pictures(&queue[1..]);
            s.sequence.lineup = Default::default();
            assert!(s.sequence.lineup.insert(queue, false));
            use ferrex_core::api::types::catalog::{LyricLine, Lyrics};
            use ferrex_player_playback::contract::{
                EventSequence, PlaybackCapabilities, PlaybackSnapshot,
                PlaybackState, PlaybackTarget,
            };
            let notes = s.detail.as_mut().unwrap().media.as_mut().unwrap();
            notes.quality = "FLAC · 44.1 kHz · 16-bit".into();
            notes.lyrics = Some(Lyrics {
                offset_ms: 0,
                lines: [
                    "Morning combs the empty pier",
                    "Blue paint gathers on my sleeve",
                    "Write the time against the rail",
                    "Before the ferries leave",
                    "In the window of the tea room",
                    "One more boat begins to glow",
                    "Save a place beside the glass",
                ]
                .into_iter()
                .enumerate()
                .map(|(n, text)| LyricLine {
                    at_ms: Some(32_000 + n as u64 * 4_000),
                    text: text.into(),
                    words: vec![],
                })
                .collect(),
            });
            s.sequence.show_lyrics = true;
            let player = &mut state.domains.player.state;
            player.untitled = Some(Untitled::Catalog);
            let mut sample = PlaybackSnapshot::new(
                player.playback_generation,
                PlaybackTarget::MPV_NATIVE_WINDOW,
                PlaybackCapabilities::default(),
            );
            sample.state = PlaybackState::Paused;
            sample.position = std::time::Duration::from_secs(45);
            sample.duration = Some(std::time::Duration::from_secs(245));
            sample.last_position_sequence = Some(EventSequence::new(9));
            sample.last_sequence = Some(EventSequence::new(10));
            // A playback tick copies the decoder clock to the timeline
            // while the lyric reader interpolates the same snapshot.
            player.last_valid_position = sample.position.as_secs_f64();
            player.last_valid_duration = sample.duration.unwrap().as_secs_f64();
            player.test_snapshot = Some(sample);
            state.domains.ui.state.view = ViewState::Player;
            let at = sequence::cue_clock(&state).unwrap();
            let notes = state
                .catalog
                .output()
                .unwrap()
                .detail
                .as_ref()
                .unwrap()
                .media
                .as_ref()
                .unwrap();
            assert_eq!(notes.cue_for(at, 0, 0).line, Some(3));
            draw(&mut renderer, &mut state, &dir.join("lyrics.jpg"));
            drop(sequence::transport(&mut state, Transport::ShowLyrics));
            assert!(!state.catalog.output().unwrap().sequence.show_lyrics);
            draw(&mut renderer, &mut state, &dir.join("now-playing.jpg"));
            drop(sequence::transport(&mut state, Transport::Panel));
            // The queue only requests covers while it is open. Deliver the
            // page's replies through the same visit checks as a real read.
            let token = state.catalog.output().unwrap().token();
            assert_eq!(queue_art.len(), 29);
            for (path, handle) in queue_art {
                let output = state.catalog.output().unwrap();
                assert!(output.pictures.waiting_for(&path));
                drop(update(
                    &mut state,
                    Message::Cover(token, path.clone(), Ok(handle)),
                ));
                assert!(
                    state.catalog.output().unwrap().covers.contains_key(&path)
                );
            }
            draw(&mut renderer, &mut state, &dir.join("queue.jpg"));
            state.domains.player.state.untitled = None;
            state.domains.player.state.test_snapshot = None;
            state.domains.player.state.last_valid_position = 0.;
            state.domains.player.state.last_valid_duration = 0.;
            state.domains.ui.state.view = ViewState::Library;
        }
        if matches!(kind, "tv.series" | "music.release" | "music.recording") {
            state.window_size = Size::new(1000., 700.);
            state.domains.ui.state.scaling_context.set_user_scale(1.5);
            crate::domains::settings::update::refresh_scaled_runtime(
                &mut state,
            );
            draw(
                &mut renderer,
                &mut state,
                &dir.join(format!("{kind}-scaled.jpg")),
            );
        }
    }
}

#[tokio::test]
async fn refresh_keeps_the_selected_title_and_retires_replaced_cards() {
    for music in [true, false] {
        let mut state = fixture(music).await;
        searching(&mut state, music);
        let tab = search::selected(&state).unwrap();
        let DomainMessage::Ui(UiMessage::Catalog(focus)) = tab.focus(Some(1))
        else {
            panic!()
        };
        drop(update(&mut state, focus));
        feed::invalidate(&mut state.catalog);
        drop(feed::sync(&mut state));
        assert!(state.catalog.feed.fetching);
        let refresh = search::selected(&state).unwrap();
        assert_eq!(refresh.count(&state, refresh.selected), Some(10));
        assert_eq!(refresh.cursor, Some(1));
        let DomainMessage::Ui(UiMessage::Catalog(old)) =
            refresh.open().unwrap()
        else {
            panic!()
        };
        let (id, current) = feed::current(&state).unwrap();
        let mut rows = current.to_vec();
        rows[0].titles.swap(1, 3);
        drop(update(
            &mut state,
            Message::Feed(id, feed::Event::Rows(Ok(rows))),
        ));
        assert_eq!(search::selected(&state).unwrap().cursor, Some(3));
        drop(update(&mut state, old));
        assert!(!visible(&state));
        let (id, current) = feed::current(&state).unwrap();
        let mut rows = current.to_vec();
        rows[0].titles.remove(3);
        drop(update(
            &mut state,
            Message::Feed(id, feed::Event::Rows(Ok(rows))),
        ));
        assert_eq!(search::selected(&state).unwrap().cursor, None);

        let mut state = fixture(music).await;
        feed::install_for_test(
            &mut state,
            vec![shelf(music)],
            Default::default(),
        );
        runtime::initialize(&mut state);
        feed::invalidate(&mut state.catalog);
        drop(feed::sync(&mut state));
        if music {
            // The search refresh above is still supported. A legacy
            // unsolicited Music row must disappear from ordinary Home.
            assert!(feed::current(&state).is_none());
            assert!(home_rows(&state).is_empty());
            continue;
        }
        let (id, current) = feed::current(&state).unwrap();
        let mut rows = current.to_vec();
        rows[0].titles[0].revision += 1;
        drop(update(
            &mut state,
            Message::Feed(id, feed::Event::Rows(Ok(rows.clone()))),
        ));
        assert_eq!(feed::current(&state).unwrap().0, id);
        feed::invalidate(&mut state.catalog);
        drop(feed::sync(&mut state));
        assert_eq!(feed::current(&state).unwrap().0, id);
        rows[0].titles.swap(1, 3);
        drop(update(
            &mut state,
            Message::Feed(id, feed::Event::Rows(Ok(rows))),
        ));
        drop(update(
            &mut state,
            Message::Feed(id, feed::Event::Play(0, 1)),
        ));
        assert!(!visible(&state));
        assert_eq!(
            home_rows(&state)[0].titles[1].target,
            title(music, 3).target
        );
    }
}

#[tokio::test]
async fn resume_controls_keep_the_bookmark_and_normal_song_picks_restart() {
    for (activity, explicit_resume, launch) in [
        (None, false, OpenPlayback::Play),
        (None, true, OpenPlayback::Resume),
        (Some("resume"), false, OpenPlayback::Resume),
    ] {
        let mut state = fixture(true).await;
        browse(&mut state, true);
        let s = state.catalog.surface.as_mut().unwrap();
        s.shelf = "songs";
        s.browser.activity = activity;
        let song = &mut s.page.as_mut().unwrap().titles[0];
        song.kind = "music.recording".to_owned();
        let item = song.target.item.clone();
        let input = if explicit_resume {
            Action::ResumeTitle(item)
        } else {
            Action::PlayTitle(item)
        };
        use futures::StreamExt;
        let go = Message::Click(s.token(), input);
        let request = update(&mut state, go);
        let s = state.catalog.surface.as_ref().unwrap();
        assert!(s.busy && s.play_on_open.is_none());
        assert!(matches!(s.nav.visit().route, CatalogRoute::Titles { .. }));
        let mut events = iced_runtime::task::into_stream(request.task)
            .expect("listen request");
        let Some(iced_runtime::Action::Output(DomainMessage::Ui(
            UiMessage::Catalog(Message::Listen(visit, replay, _)),
        ))) = events.next().await
        else {
            panic!("expected detached listening request")
        };
        assert!(visit == s.token());
        assert_eq!(replay, launch == OpenPlayback::Play);
    }
}

#[tokio::test]
async fn late_home_refresh_cannot_overwrite_a_confirmed_edit() {
    for music in [true, false] {
        let mut state = fixture(music).await;
        feed::install_for_test(
            &mut state,
            vec![shelf(music)],
            Default::default(),
        );
        runtime::initialize(&mut state);
        let (id, original) = feed::current(&state).unwrap();
        if music {
            let delayed = original.to_vec();
            feed::invalidate(&mut state.catalog);
            drop(feed::sync(&mut state));
            drop(update(
                &mut state,
                Message::Feed(id, feed::Event::Rows(Ok(delayed))),
            ));
            assert!(!state.catalog.feed.fetching);
            assert!(home_rows(&state).is_empty());
            continue;
        }
        let mut after = original.to_vec();
        after[0].titles[0].revision += 1;
        feed::invalidate(&mut state.catalog);
        drop(feed::sync(&mut state));
        assert!(state.catalog.feed.fetching);
        feed::invalidate(&mut state.catalog);
        drop(update(
            &mut state,
            Message::Feed(id, feed::Event::Rows(Ok(vec![]))),
        ));
        assert!(state.catalog.feed.fetching);
        assert_eq!(feed::current(&state).unwrap().0, id);
        assert_eq!(home_rows(&state).len(), 1);
        let revision = after[0].titles[0].revision;
        drop(update(
            &mut state,
            Message::Feed(id, feed::Event::Rows(Ok(after))),
        ));
        assert!(!state.catalog.feed.fetching);
        assert_eq!(feed::current(&state).unwrap().0, id);
        assert_eq!(home_rows(&state)[0].titles[0].revision, revision);
    }
}

#[tokio::test]
async fn native_home_card_goes_back_to_the_calling_shelf() {
    for music in [true, false] {
        let mut state = fixture(music).await;
        feed::install_for_test(
            &mut state,
            vec![shelf(music)],
            Default::default(),
        );
        runtime::initialize(&mut state);
        let caller = state.tab_manager.active_tab_id();
        let id = feed::current(&state).unwrap().0;
        let browse_at = state.domains.ui.state.library_surfaces.browse_library;
        drop(update(
            &mut state,
            Message::Feed(id, feed::Event::Open(0, 2)),
        ));
        assert!(desktop::contextual(&state));
        assert_eq!(
            desktop::back_label(&state).as_deref(),
            Some("Back to Home")
        );
        drop(feed::sync(&mut state));
        drop(back(&mut state));
        assert_eq!(state.domains.ui.state.scope, Scope::Home);
        assert_eq!(
            state.domains.ui.state.library_surfaces.browse_library,
            browse_at
        );
        assert_eq!(state.tab_manager.active_tab_id(), caller);
        assert!(!visible(&state));
        assert_eq!(home_rows(&state).len(), usize::from(!music));
        assert_ne!(feed::current(&state).map(|(id, _)| id), Some(id));
    }
}

fn searching(state: &mut State, music: bool) {
    use crate::domains::{
        search::types::SearchPresentation, ui::search_sessions::Route,
    };
    let ui = &mut state.domains.ui.state;
    let session = Uuid::new_v4();
    ui.search_sessions.active = session;
    ui.view = ViewState::Search(Route::Results(session));
    state.domains.search.state.query =
        if music { "Air" } else { "Winter" }.into();
    state.domains.search.state.presentation = SearchPresentation::Page;
    let mut row = shelf(music);
    row.key = if music {
        "music_matches"
    } else {
        "anime_matches"
    }
    .into();
    row.label = if music { "Music" } else { "Anime" }.into();
    let art = pictures(&row.titles);
    feed::install_for_test(state, vec![row], art);
    state.catalog.feed.query = Some(state.domains.search.state.query.clone());
    let tabs = search::tabs(state).unwrap();
    let available = tabs.extra().collect::<Vec<_>>();
    assert_eq!(available.len(), 1);
    let DomainMessage::Ui(UiMessage::Catalog(select)) =
        tabs.select(available[0])
    else {
        panic!()
    };
    drop(update(state, select));
    assert!(search::selected(state).is_some());
}

#[tokio::test]
async fn a_full_preview_offers_the_same_search_in_other_granted_libraries() {
    for music in [true, false] {
        let mut state = fixture(music).await;
        searching(&mut state, music);
        let (current, rows) = feed::current(&state).unwrap();
        let mut row = rows[0].clone();
        let s = state.catalog.surface.as_mut().unwrap();
        let first = s.folders[0].clone();
        assert_eq!(feed::search_destinations(s, &row).count(), 0);
        for n in 6..=9 {
            let mut folder = first.clone();
            folder.id = Uuid::from_u128(n).to_string();
            folder.name = format!("Library {n}");
            if n == 7 {
                folder.is_private = true;
            }
            if n == 8 {
                folder.enabled = false;
            }
            if n == 9 {
                folder.family =
                    if music { "mixed_video" } else { "music" }.into();
            }
            s.folders.push(folder);
        }
        row.titles = (0..24).map(|n| title(music, n)).collect();
        assert_eq!(
            feed::search_destinations(s, &row)
                .map(|x| x.id.clone())
                .collect::<Vec<_>>(),
            vec![first.id.clone(), Uuid::from_u128(6).to_string()]
        );
        drop(update(
            &mut state,
            Message::Feed(current, feed::Event::Rows(Ok(vec![row]))),
        ));
        let next = feed::current(&state).unwrap().0;
        for id in 7..=9 {
            drop(update(
                &mut state,
                Message::Feed(
                    next,
                    feed::Event::More(0, Uuid::from_u128(id).to_string()),
                ),
            ));
            assert!(search::selected(&state).is_some());
        }
        let expected = state.domains.search.state.query.clone();
        drop(update(
            &mut state,
            Message::Feed(next, feed::Event::More(0, first.id)),
        ));
        let s = state.catalog.surface.as_ref().unwrap();
        assert_eq!(s.submitted, expected);
        assert_eq!(s.search, expected);
        drop(feed::sync(&mut state));
        drop(back(&mut state));
        assert!(search::selected(&state).is_some());
    }
}

fn extra_family(state: &mut State, family: &str, enabled: bool) {
    let s = state.catalog.surface.as_mut().unwrap();
    let mut folder = s.folders[0].clone();
    folder.id = Uuid::from_u128(1000 + s.folders.len() as u128).to_string();
    folder.enabled = enabled;
    folder.family = family.into();
    s.folders.push(folder);
}

#[tokio::test]
async fn search_starts_in_the_only_granted_family_and_skips_disabled_tabs() {
    use crate::domains::search::types::SearchMediaTab;
    use search::Tab;
    for music in [true, false] {
        let mut state = fixture(music).await;
        extra_family(&mut state, "movies", false);
        searching(&mut state, music);
        // No selection has been recorded in this new session.
        state.catalog.find = Default::default();
        let tab = search::selected(&state).expect("catalog results directly");
        let first = if music { Tab::Music } else { Tab::Anime };
        assert_eq!(tab.selected, first);
        assert!(!tab.indexed);
        assert_eq!(tab.step(false).0, first.id());
        assert!(search::guidance(&state).is_some());
        let DomainMessage::Ui(UiMessage::Catalog(stale)) =
            tab.select(Tab::Indexed(SearchMediaTab::Movies))
        else {
            panic!()
        };
        drop(update(&mut state, stale));
        assert_eq!(search::tabs(&state).unwrap().selected, first);
        let DomainMessage::Ui(UiMessage::Catalog(scroll)) =
            tab.offset_message(false, 92.)
        else {
            panic!()
        };
        drop(update(&mut state, scroll));
        extra_family(
            &mut state,
            if music { "mixed_video" } else { "music" },
            true,
        );
        let other = if music { Tab::Anime } else { Tab::Music };
        state
            .catalog
            .surface
            .as_mut()
            .unwrap()
            .folders
            .rotate_right(1);
        assert_eq!(search::selected(&state).unwrap().selected, first);
        for expected in [other, first] {
            let t = search::selected(&state).unwrap();
            if t.selected != expected {
                let (_, DomainMessage::Ui(UiMessage::Catalog(switch))) =
                    t.step(true)
                else {
                    panic!()
                };
                drop(update(&mut state, switch));
            }
            let switched = search::selected(&state).unwrap();
            assert_eq!(switched.selected, expected);
            assert_eq!(
                switched.position(&state, false),
                if expected == first { 92. } else { 0. }
            );
        }
    }
}

#[tokio::test]
async fn granted_search_tabs_open_their_own_results_and_keep_the_callers_scroll()
 {
    for music in [true, false] {
        let mut state = fixture(music).await;
        extra_family(&mut state, "movies", true);
        extra_family(&mut state, "tvshows", true);
        searching(&mut state, music);
        assert!(search::tabs(&state).unwrap().indexed);
        assert!(search::guidance(&state).is_none());
        let tab = search::selected(&state).unwrap();
        let feed_id = search::feed_id(&state);
        let DomainMessage::Ui(UiMessage::Catalog(scroll)) =
            tab.scroll(feed_id, false, 188.)
        else {
            panic!()
        };
        drop(update(&mut state, scroll));
        assert_eq!(tab.position(&state, false), 188.);
        assert_eq!(tab.position(&state, true), 0.);
        drop(update(
            &mut state,
            Message::Feed(feed_id, feed::Event::Open(0, 0)),
        ));
        assert_eq!(
            desktop::back_label(&state).as_deref(),
            Some("Back to Search")
        );
        drop(feed::sync(&mut state));
        drop(back(&mut state));
        assert!(state.domains.search.state.presentation.is_open());
        let restored = search::selected(&state).unwrap();
        assert_eq!(restored.position(&state, false), 188.);
        assert_eq!(restored.count(&state, restored.selected), Some(10));
        let (_, DomainMessage::Ui(UiMessage::Catalog(next))) =
            restored.step(false)
        else {
            panic!()
        };
        drop(update(&mut state, next));
        assert!(search::selected(&state).is_none());
        assert!(feed::search_results(&state).is_none());
        state.content_access = None;
        assert!(search::tabs(&state).is_none());
    }
}

fn playlist(state: &mut State) {
    use ferrex_client_core::catalog::{
        CatalogListEntry, CatalogPlaylistAccess,
    };
    let s = state.catalog.surface.as_mut().unwrap();
    let library = s.selected().unwrap().id.clone();
    let entries = s
        .page
        .as_ref()
        .unwrap()
        .titles
        .iter()
        .enumerate()
        .map(|(i, t)| CatalogListEntry {
            id: Uuid::from_u128((2010 + i) as u128).to_string(),
            title: t.clone(),
        })
        .collect::<Vec<_>>();
    let lists = [
        "Sunday on the coast",
        "Into the night",
        "Road trip",
        "Low light",
        "Evening piano",
    ]
    .into_iter()
    .enumerate()
    .map(|(i, name)| CatalogPlaylist {
        library: library.clone(),
        id: Uuid::from_u128((300 + i) as u128).to_string(),
        revision: 1,
        name: name.into(),
        rule: None,
        imported: i == 2,
        access: (i != 2).then(|| CatalogPlaylistAccess {
            owner: i != 4,
            visibility: if i == 1 {
                "public"
            } else if i == 3 {
                "private"
            } else {
                "shared"
            }
            .to_string(),
            shared_progress: i == 1,
            record_listens: i != 3,
            smart: false,
            station: Uuid::from_u128((700 + i) as u128).to_string(),
        }),
    })
    .collect::<Vec<_>>();
    s.lists.visible = true;
    s.lists.selected = Some(lists[0].clone());
    s.lists.page = Some(CatalogPlaylists {
        library,
        lists,
        entries,
    });
}

#[tokio::test]
async fn a_search_does_not_evict_the_calling_home_or_revive_its_old_buttons() {
    use super::super::search_sessions::Route;
    let mut state = fixture(false).await;
    let row = shelf(false);
    let handles = pictures(&row.titles[..1]);
    feed::install_for_test(&mut state, vec![row], handles);
    runtime::initialize(&mut state);
    let home = feed::current(&state).unwrap().0;
    let expected = geometry::sections(&state, &runtime::specs(&state));
    state.domains.ui.state.view =
        ViewState::Search(Route::Results(Uuid::new_v4()));
    state.domains.search.state.query = "Air".into();
    drop(feed::sync(&mut state));
    assert!(state.catalog.home.is_some());
    let reading = feed::current(&state).unwrap().0;
    assert_ne!(reading, home);
    state.domains.ui.state.view = ViewState::Library;
    drop(feed::sync(&mut state));
    assert!(state.catalog.home.is_none());
    assert_ne!(feed::current(&state).unwrap().0, home);
    assert_eq!(
        expected,
        geometry::sections(&state, &runtime::specs(&state))
    );
    drop(update(
        &mut state,
        Message::Feed(home, feed::Event::Play(0, 2)),
    ));
    drop(update(
        &mut state,
        Message::Feed(reading, feed::Event::Rows(Ok(vec![]))),
    ));
    assert_eq!(home_rows(&state).len(), 1);
    assert!(!visible(&state));
    state.domains.ui.state.view =
        ViewState::Search(Route::Results(Uuid::new_v4()));
    drop(feed::sync(&mut state));
    assert!(state.catalog.home.is_some());
    state.content_access = None;
    drop(feed::sync(&mut state));
    assert!(state.catalog.home.is_none());
    assert!(feed::current(&state).is_none());
}

#[tokio::test]
async fn native_search_navigation_opens_only_the_selected_catalog_result() {
    use super::super::views::components::search_dropdown;
    use iced::keyboard::key::Named;
    fn key(state: &State, key: Named) -> Message {
        let mut sim = iced_test::Simulator::with_size(
            iced::Settings::default(),
            state.window_size,
            search_dropdown::view_search_overlay(state).unwrap(),
        );
        assert_eq!(sim.tap_key(key), iced::event::Status::Captured);
        let mut keys = sim.into_messages().filter_map(|m| match m {
            DomainMessage::Ui(UiMessage::Catalog(
                message @ (Message::SearchCursor(..)
                | Message::Feed(_, feed::Event::Open(..))),
            )) => Some(message),
            DomainMessage::Search(
                crate::domains::search::SearchMessage::SelectCurrent
                | crate::domains::search::SearchMessage::SelectNext,
            ) => panic!("input went to the hidden movie tab"),
            _ => None,
        });
        let chosen = keys.next().expect("a single visible target");
        assert!(keys.next().is_none());
        chosen
    }
    for music in [true, false] {
        let mut state = fixture(music).await;
        searching(&mut state, music);
        for expected in [0, 1] {
            let input = key(&state, Named::ArrowDown);
            drop(update(&mut state, input));
            assert_eq!(
                search::selected(&state).unwrap().cursor,
                Some(expected)
            );
        }
        let open = key(&state, Named::Enter);
        let old = open.clone();
        drop(update(&mut state, open));
        let expected = title(music, 1).target;
        assert!(matches!(active(&state).unwrap().nav.visit().route,
            CatalogRoute::Detail{library,item} if item==expected.item && library==expected.library));
        drop(feed::sync(&mut state));
        drop(back(&mut state));
        assert_eq!(search::selected(&state).unwrap().cursor, Some(1));
        drop(update(&mut state, old));
        assert!(!visible(&state));
        let clear = key(&state, Named::Escape);
        drop(update(&mut state, clear));
        assert!(search::selected(&state).unwrap().cursor.is_none());
    }
}

#[tokio::test]
async fn saved_order_is_bound_to_an_editable_playlist_and_its_revision() {
    use ListInput as Edit;
    for music in [true, false] {
        let mut state = fixture(music).await;
        browse(&mut state, music);
        playlist(&mut state);
        let s = state.catalog.surface.as_mut().unwrap();
        let list = s.lists.selected.clone().unwrap();
        for index in [2, 4] {
            s.lists.selected =
                Some(s.lists.page.as_ref().unwrap().lists[index].clone());
            assert!(playlists::act(s, Edit::Arrange(1)).is_none());
        }
        s.lists.selected = Some(CatalogPlaylist {
            rule: Some(s.smart_defaults()),
            ..list.clone()
        });
        assert!(playlists::act(s, Edit::Arrange(1)).is_none());
        s.lists.selected = Some(list);
        drop(playlists::act(s, Edit::Arrange(1)));
        let moving = s.lists.moving.as_ref().unwrap();
        assert_eq!(moving.number, 2);
        assert!(!s.lists.can_play_alone());
        for invalid in [
            Edit::Play(None),
            Edit::Earlier(1),
            Edit::Remove(1),
            Edit::PlaceBefore(Some(1)),
            Edit::PlaceBefore(Some(2)),
            Edit::PlaceBefore(Some(usize::MAX)),
        ] {
            assert!(playlists::act(s, invalid).is_none());
        }
        assert!(!s.busy);
        let mut page = s.lists.page.take().unwrap();
        page.lists[0].revision += 1;
        drop(playlists::received(s, page, None));
        assert!(s.lists.moving.is_none());
        assert!(
            s.notice
                .as_ref()
                .is_some_and(|e| e.contains("playlist changed"))
        );
        assert!(playlists::act(s, Edit::PlaceBefore(None)).is_none());
        assert!(!s.busy);
    }
}

#[tokio::test]
async fn move_a_saved_occurrence_to_a_different_page() {
    use ListInput as Edit;
    for music in [true, false] {
        let mut state = fixture(music).await;
        browse(&mut state, music);
        playlist(&mut state);
        let s = state.catalog.surface.as_mut().unwrap();
        let list = s.lists.selected.clone().unwrap();
        let mut second = s.lists.page.clone().unwrap();
        second.entries.truncate(2);
        // Both pages may contain the same recordings. Only occurrence IDs change.
        for (i, row) in second.entries.iter_mut().enumerate() {
            row.id = Uuid::from_u128(5000 + i as u128).to_string();
        }
        let count = s.lists.page.as_ref().unwrap().entries.len();
        s.lists.next = Some(
            s.session()
                .unwrap()
                .playlists(
                    &list.library,
                    CatalogListAction::Read { list: list.clone() },
                )
                .unwrap(),
        );
        drop(playlists::act(s, Edit::Arrange(count - 1)));
        assert!(!s.lists.moving.as_ref().unwrap().last);
        let previous = s.token();
        drop(playlists::act(s, Edit::More));
        assert!(s.busy && !s.changing);
        assert_ne!(previous, s.token());
        s.busy = false;
        drop(playlists::received(s, second, None));
        assert_eq!(s.lists.start(), count);
        assert!(playlists::act(s, Edit::PlaceBefore(Some(0))).is_none());
        drop(playlists::act(s, Edit::PlaceBefore(Some(1))));
        assert!(s.busy && s.changing && s.lists.moving.is_none());
    }
}

#[tokio::test]
async fn smart_lists_submit_only_a_valid_visible_rule_for_this_family() {
    use ListInput as Edit;
    for music in [true, false] {
        let mut state = fixture(music).await;
        browse(&mut state, music);
        playlist(&mut state);
        assert!(handles_back(&state));
        assert_eq!(desktop::back_label(&state).unwrap(), "Back to Playlists");
        let s = state.catalog.surface.as_mut().unwrap();
        if music {
            assert!(s.lists.can_play_alone());
            drop(playlists::act(s, Edit::Play(Some(0))));
            assert!(!s.lists.can_play_alone());
            drop(playlists::act(s, Edit::Back));
        }
        s.lists.selected = None;
        s.submitted = "Tide".into();
        drop(playlists::act(s, Edit::Edit));
        drop(playlists::act(s, Edit::Name("Afternoon".into())));
        drop(playlists::act(s, Edit::Mode(true)));
        assert_eq!(s.lists.draft.as_ref().unwrap().query, "Tide");
        let axis = if music { "performers" } else { "studios" };
        let other = if music { "studios" } else { "performers" };
        drop(playlists::act(s, Edit::Source(axis)));
        drop(playlists::act(s, Edit::Source(other)));
        drop(playlists::act(s, Edit::Smart));
        assert!(!s.busy);
        assert!(s.notice.is_some());
        drop(playlists::act(s, Edit::Match("South".into())));
        drop(playlists::act(s, Edit::Minimum(3)));
        drop(playlists::act(s, Edit::Favorites));
        drop(playlists::act(s, Edit::Unplayed));
        let rule = s.lists.draft.as_ref().unwrap();
        assert_eq!(rule.view, axis);
        assert_eq!(rule.query, "South");
        assert_eq!(rule.minimum_rating, 3);
        assert!(rule.favorites_only && rule.unplayed_only);
        drop(playlists::act(s, Edit::Smart));
        assert!(s.busy);
        assert!(s.notice.is_none());
    }
}

async fn reference_views(renderer: &mut iced::Renderer, dir: &std::path::Path) {
    use super::super::{
        library_ui::all_libraries::movie_grid_sample,
        views::{
            browse_controls,
            tenfoot::detail::tests::{
                story_details_with_seasons, story_movie_details,
            },
        },
    };
    let show =
        |renderer: &mut iced::Renderer, mut state: Box<State>, name: &str| {
            state.interface_mode = crate::state::InterfaceMode::Desktop;
            if state.windows.get(WindowKind::Main).is_none() {
                state
                    .windows
                    .set(WindowKind::Main, iced::window::Id::unique());
            }
            state.windows.focused = state.windows.get(WindowKind::Main);
            state.domains.settings.display.reduce_poster_motion = true;
            state.window_size = Size::new(1440., 900.);
            browse_controls::synchronize(&mut state);
            crate::common::input_focus::synchronize(&mut state);
            draw(
                renderer,
                &mut state,
                &dir.join(format!("reference-{name}.jpg")),
            );
        };
    for (mode, name) in
        [(ViewMode::Posters, "browse"), (ViewMode::Wide, "wide")]
    {
        let mut state = Box::pin(movie_grid_sample(mode)).await;
        state.domains.ui.state.view = ViewState::Library;
        show(renderer, state, name);
    }
    let (state, _, _) = Box::pin(story_details_with_seasons(&[1, 2], 6)).await;
    show(renderer, state, "series");
    let (state, _) = Box::pin(story_movie_details()).await;
    show(renderer, state, "movie");
}
