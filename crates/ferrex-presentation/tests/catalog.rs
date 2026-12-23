use ferrex_presentation::catalog::*;
use uuid::Uuid;
fn id(n: u128) -> String {
    Uuid::from_u128(n).to_string()
}

#[test]
fn a_late_visit_cannot_open_an_equal_detail_or_another_library() {
    let mut stack = CatalogNavigation::default();
    let titles = stack
        .push(0, CatalogRoute::Titles { library: id(1) })
        .unwrap();
    assert!(
        stack
            .push(
                titles.serial,
                CatalogRoute::Detail {
                    library: id(2),
                    item: id(3)
                }
            )
            .is_none()
    );
    let detail = CatalogRoute::Detail {
        library: id(1),
        item: id(3),
    };
    let a = stack.push(titles.serial, detail.clone()).unwrap();
    let parent = stack.back(a.serial).unwrap();
    let b = stack.push(parent.serial, detail.clone()).unwrap();
    let play = CatalogRoute::Playing {
        library: id(1),
        item: id(3),
    };
    assert!(stack.push(a.serial, play.clone()).is_none());
    let playing = stack.push(b.serial, play).unwrap();
    assert_eq!(stack.back(playing.serial).unwrap().route, detail);
    assert_eq!(stack.reset().route, CatalogRoute::Libraries);
    assert!(stack.back(b.serial).is_none());
}

#[test]
fn changing_outputs_cannot_invent_a_presentation() {
    use CatalogAction::*;
    assert_eq!(catalog_action("film.movie", true, false, true), Viewing);
    assert_eq!(catalog_action("tv.episode", false, true, true), Unavailable);
    assert_eq!(catalog_action("tv.season", true, false, false), Episodes);
    assert_eq!(catalog_action("music.recording", true, true, false), Audio);
    assert_eq!(catalog_action("book.volume", true, true, true), Unsupported);
    assert_eq!(catalog_action("future.kind", true, true, true), Unsupported);
    assert_eq!(
        catalog_action("personal.video", true, true, false),
        Unsupported
    );
    assert_eq!(catalog_action("personal.video", true, false, true), Video);
}

#[test]
fn a_saved_sample_waits_for_its_own_receipt_even_when_playback_stops() {
    let mut journal = CatalogProgress::new(3, Some(42_000), Some(9_000));
    journal.observe(20_000);
    let first = journal.prepare(id(4), 100, true).unwrap();
    journal.observe(23_000);
    journal.failed(&id(4));
    assert!(journal.prepare(id(5), 120, true).is_none());
    assert_eq!(journal.retry(), Some(first.clone()));
    assert!(journal.retry().is_none());
    assert!(!journal.acknowledge(&id(5), 4));
    assert!(!journal.acknowledge(&id(4), 5));
    assert!(journal.acknowledge(&id(4), 4));
    assert!(journal.unsettled());
    assert!(journal.prepare(id(5), 200, false).is_none());
    journal.observe(42_000);
    let last = journal.prepare(id(5), 300, true).unwrap();
    assert_eq!((last.source_ms, last.expected_revision), (23_000, 4));
    assert!(journal.acknowledge(&id(5), 5));
    assert!(!journal.unsettled());
}

#[test]
fn series_order_keeps_each_parent_and_rejects_an_old_selection() {
    use CatalogRoute::*;
    let mut stack = CatalogNavigation::default();
    let titles = stack.push(0, Titles { library: id(1) }).unwrap();
    let show = stack
        .push(
            titles.serial,
            Detail {
                library: id(1),
                item: id(2),
            },
        )
        .unwrap();
    assert!(
        stack
            .push(
                show.serial,
                Children {
                    library: id(1),
                    parent: id(3),
                    scheme: "season".into()
                }
            )
            .is_none()
    );
    let seasons = stack
        .push(
            show.serial,
            Children {
                library: id(1),
                parent: id(2),
                scheme: "season".into(),
            },
        )
        .unwrap();
    let season = stack
        .push(
            seasons.serial,
            Detail {
                library: id(1),
                item: id(3),
            },
        )
        .unwrap();
    let episodes = stack
        .push(
            season.serial,
            Children {
                library: id(1),
                parent: id(3),
                scheme: "episode".into(),
            },
        )
        .unwrap();
    let episode = stack
        .push(
            episodes.serial,
            Detail {
                library: id(1),
                item: id(4),
            },
        )
        .unwrap();
    assert!(
        stack
            .push(
                episode.serial,
                Children {
                    library: id(1),
                    parent: id(4),
                    scheme: "episode".into()
                }
            )
            .is_none()
    );
    let parent = stack.back(episode.serial).unwrap();
    assert_eq!(parent.route, episodes.route);
    assert!(stack.push(episodes.serial, episode.route).is_none());
    assert_eq!(stack.back(parent.serial).unwrap().route, season.route);
}
