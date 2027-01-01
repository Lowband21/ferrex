//! A desktop can host selected album collections even when no server
//! supplied video recommendations are needed.
use super::*;
use ferrex_core::api::types::{
    catalog::{ItemId, ItemRef, Summary},
    collections::CollectionId,
    home::{
        HomeCatalogEntry, HomeRow, HomeRowKind, HomeRowSource, HomeRowState,
    },
};

fn albums(state: &State) -> HomeRow {
    let library = LibraryId(
        state.catalog.surface.as_ref().unwrap().folders[0]
            .id
            .parse()
            .unwrap(),
    );
    let id = CollectionId(Uuid::from_u128(8934));
    let mut row =
        runtime::layout::snapshot(state).unwrap().wire().rows[0].clone();
    row.kind = HomeRowKind::Collection;
    row.title = "Recently released albums".into();
    row.row_key = format!("collection_{}", id.0);
    row.position = 1;
    row.items.clear();
    row.state = HomeRowState::Ready;
    row.hidden = false;
    row.collection_id = Some(id);
    row.definition_revision = Some("4".into());
    row.source = Some(HomeRowSource::Collection {
        collection_id: id,
        definition_revision: 4,
        rule_hash: None,
        window_limit: Some(40),
        membership_fingerprint: None,
        evaluated_at: chrono::Utc::now(),
        catalog: MUSIC
            .iter()
            .enumerate()
            .map(|(i, (album, artist))| HomeCatalogEntry {
                position: i as u16,
                summary: Summary {
                    target: ItemRef {
                        library,
                        item: ItemId(Uuid::from_u128(89100 + i as u128)),
                    },
                    kind: "music.release".into(),
                    title: (*album).into(),
                    revision: 1,
                    available: true,
                    cover_revision: Some(1),
                    byline: Some((*artist).into()),
                    gap_from: None,
                },
            })
            .collect(),
    });
    assert!(row.valid_catalog(40));
    row
}

#[tokio::test]
async fn placements_keep_exactly_one_row_and_retire_with_the_home_visit() {
    let mut state = home_fixture(true, true).await;
    drop(feed::sync(&mut state));
    assert!(runtime::specs(&state).is_empty());
    let mut row = albums(&state);
    runtime::layout::install_preview_rows(&mut state, vec![row.clone()]);
    drop(feed::sync(&mut state));
    let (visit, rows) = feed::current(&state).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].titles.len(), MUSIC.len());
    assert!(home_rows(&state).is_empty());
    assert!(!state.catalog.feed.fetching);
    let specs = runtime::specs(&state);
    assert_eq!(specs.len(), 1);
    assert_eq!(specs[0].title, row.title);
    assert!(
        feed::attached_card(&state, &row, 0, specs[0].key.carousel.clone())
            .is_some()
    );
    drop(feed::sync(&mut state));
    assert_eq!(state.catalog.feed.id, visit);
    let token = state.catalog.surface.as_ref().unwrap().nav.visit().serial;
    row.hidden = true;
    runtime::layout::install_preview_rows(&mut state, vec![row]);
    drop(feed::update(&mut state, visit, feed::Event::Open(0, 0)));
    assert_eq!(
        state.catalog.surface.as_ref().unwrap().nav.visit().serial,
        token
    );
    drop(feed::sync(&mut state));
    assert!(runtime::specs(&state).is_empty());
    assert!(feed::current(&state).is_none());
    assert!(empty_home(&state).is_some());
}
#[tokio::test]
#[ignore = "headless WGPU and isolated FERREX_DESIGN_CAPTURE_DIR"]
async fn capture_album_placement() {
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

    let mut state = fixture(true).await;
    let mut base =
        runtime::layout::snapshot(&state).unwrap().wire().rows[0].clone();
    base.position = 0;
    let row = albums(&state);
    runtime::layout::install_preview_rows(&mut state, vec![base, row]);
    drop(feed::sync(&mut state));
    let (visit, rows) = feed::current(&state).unwrap();
    let art = pictures(&rows[0].titles);
    for (key, cover) in art {
        drop(feed::update(
            &mut state,
            visit,
            feed::Event::Art(key, Ok(cover)),
        ));
    }
    runtime::initialize(&mut state);
    draw(&mut renderer, &mut state, &dir.join("placed-albums.jpg"));
}
