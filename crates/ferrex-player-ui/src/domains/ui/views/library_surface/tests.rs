use super::*;
#[test]
fn occurrence_anchors_survive_presentation_change_without_collapsing_duplicate_media()
 {
    let cards: Vec<_> = ["first-copy", "second-copy", "third"]
        .into_iter()
        .map(|id| LibraryCard {
            key: ItemKey(id.into()),
            media: None,
            title: "Unavailable title".into(),
            metadata: String::new(),
            synopsis: None,
            backdrop: None,
        })
        .collect();
    let posters =
        SurfaceGeometry::new(ViewMode::Posters, 700.0, 1.0, 200.0, 330.0);
    let wide = SurfaceGeometry::new(ViewMode::Wide, 700.0, 1.0, 200.0, 330.0);
    let second = &cards[1].key;
    assert_eq!(posters.offset_for(Some(second), &cards), 0.0);
    assert_eq!(wide.offset_for(Some(second), &cards), wide.row_height);
    assert_ne!(cards[0].key, cards[1].key);
}
