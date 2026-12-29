use super::*;

fn manifest(kind: ItemKind, content: Content) -> Manifest {
    Manifest {
        target: ItemRef {
            library: LibraryId::new(),
            item: ItemId::generate(),
        },
        kind,
        edition: EditionId::generate(),
        rendition: RenditionId::generate(),
        revision: 1,
        content,
        parts: vec![Part {
            id: PartId::generate(),
            asset: AssetId::generate(),
            asset_revision: 1,
            extent: Extent::Whole,
            duration_ms: None,
        }],
    }
}

fn mark(manifest: &Manifest, location: Locator) -> Bookmark {
    Bookmark {
        target: manifest.target,
        edition: manifest.edition,
        manifest_revision: manifest.revision,
        location,
    }
}

#[test]
fn optional_picture_and_visualization_share_the_recording() {
    use Presentation::*;
    let kind = ItemKind::Recording;
    let speaker = Outputs {
        audio: true,
        ..Default::default()
    };
    let screen = Outputs {
        video: true,
        visualization: true,
        ..speaker
    };
    assert_eq!(kind.family(), LibraryFamily::Music);
    for content in [Content::Audio, Content::AudioVideo] {
        assert_eq!(speaker.select(kind, content, Automatic), Some(Audio));
        assert_eq!(speaker.select(kind, content, Visualize), None);
        assert_eq!(screen.select(kind, content, Visualize), Some(Visualize));
        assert_eq!(screen.select(kind, content, Audio), Some(Audio));
    }
    assert_eq!(
        screen.select(kind, Content::AudioVideo, Automatic),
        Some(Video)
    );
    assert_eq!(screen.select(kind, Content::Audio, Video), None);
    assert_eq!(screen.select(kind, Content::Video, Automatic), None);
    assert_eq!(
        speaker.select(ItemKind::Movie, Content::AudioVideo, Automatic),
        None
    );
    assert_eq!(
        Outputs::default().select(kind, Content::Audio, Automatic),
        None
    );
}

#[test]
fn clips_and_cuts_keep_independent_positions_even_on_the_same_asset() {
    let mut clip = manifest(ItemKind::PersonalVideo, Content::Video);
    clip.parts[0].duration_ms = Some(42_000);
    let bookmark = mark(
        &clip,
        Locator::Time {
            part: clip.parts[0].id,
            offset_ms: 20_000,
        },
    );
    assert!(matches!(
        clip.resolve(&bookmark),
        Some(ResolvedPosition::Time {
            source_ms: 20_000,
            ..
        })
    ));
    let mut other = clip.clone();
    other.edition = EditionId::generate();
    assert!(other.resolve(&bookmark).is_none());
    other = clip.clone();
    other.target.library = LibraryId::new();
    assert!(other.resolve(&bookmark).is_none());
    clip.revision += 1;
    assert!(clip.resolve(&bookmark).is_none());
}

#[test]
fn multi_episode_asset_never_invents_a_seek_boundary() {
    let mut episode = manifest(ItemKind::Episode, Content::AudioVideo);
    episode.parts[0].duration_ms = Some(48 * 60_000);
    episode.parts[0].extent = Extent::Shared { ordinal: 1 };
    let mut pos = mark(
        &episode,
        Locator::Time {
            part: episode.parts[0].id,
            offset_ms: 60_000,
        },
    );
    assert!(episode.valid());
    assert!(episode.resolve(&pos).is_none());
    episode.parts[0].extent = Extent::Segment {
        start_ms: 23 * 60_000,
        end_ms: 48 * 60_000,
    };
    assert!(matches!(
        episode.resolve(&pos),
        Some(ResolvedPosition::Time {
            source_ms: 1_440_000,
            ..
        })
    ));
    for offset_ms in [25 * 60_000, u64::MAX] {
        pos.location = Locator::Time {
            part: episode.parts[0].id,
            offset_ms,
        };
        assert!(episode.resolve(&pos).is_none());
    }
    episode.parts[0].extent = Extent::Segment {
        start_ms: 30,
        end_ms: 20,
    };
    assert!(!episode.valid());
}

#[test]
fn document_positions_remain_typed_and_bound_to_a_part() {
    let mut book = manifest(ItemKind::Book, Content::Text);
    let part = book.parts[0].id;
    let text = mark(
        &book,
        Locator::Text {
            part,
            fragment: Some("opening".into()),
            progression_ppm: 120_000,
        },
    );
    let mut page = mark(
        &book,
        Locator::Page {
            part,
            page: 16,
            within_page_ppm: 250_000,
        },
    );
    assert!(matches!(
        book.resolve(&text),
        Some(ResolvedPosition::Text {
            fragment: Some("opening"),
            ..
        })
    ));
    assert!(book.resolve(&page).is_none());
    book.content = Content::Pages;
    assert!(book.resolve(&text).is_none());
    assert!(matches!(
        book.resolve(&page),
        Some(ResolvedPosition::Page { page: 16, .. })
    ));
    page.location = Locator::Page {
        part,
        page: 16,
        within_page_ppm: 1_000_001,
    };
    assert!(book.resolve(&page).is_none());
    book.parts.push(book.parts[0].clone());
    assert!(!book.valid());
}

#[test]
fn placements_do_not_grant_cross_library_access_or_change_recording_identity() {
    let child = manifest(ItemKind::Recording, Content::Audio).target;
    let mut placement = Placement {
        id: PlacementId::generate(),
        parent: ItemRef {
            library: child.library,
            item: ItemId::generate(),
        },
        child,
        scheme: "disc-1".into(),
        position: 3,
        edition: None,
    };
    for _ in 0..2 {
        assert!(placement.valid_for(ItemKind::Release, ItemKind::Recording));
        assert!(!placement.valid_for(ItemKind::Release, ItemKind::Episode));
        placement.id = PlacementId::generate();
        placement.parent.item = ItemId::generate();
    }
    placement.parent.library = LibraryId::new();
    assert!(!placement.valid_for(ItemKind::Release, ItemKind::Recording));
}

#[test]
fn mixed_video_shares_video_identities_only() {
    for &kind in ItemKind::ALL {
        for &family in LibraryFamily::ALL {
            assert_eq!(
                family.accepts_kind(kind),
                family == kind.family()
                    || (family == LibraryFamily::MixedVideo
                        && kind.family().projects_video())
            );
        }
    }
    assert!(!LibraryFamily::MixedVideo.private_by_default());
    assert!(LibraryFamily::MixedVideo.video_library().is_none());
}
