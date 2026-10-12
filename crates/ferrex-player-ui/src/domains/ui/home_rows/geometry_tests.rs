//! Controlled layout reports prove routing/continuity, not native raster fit.
use super::*;
use crate::domains::ui::home_rows::demand;
use crate::domains::ui::{
    tabs::HomeFocusState, views::virtual_carousel::types::CarouselKey,
};

fn section(
    id: u128,
    title: &'static str,
    kind: Kind,
    top: f32,
    height: f32,
) -> Section {
    Section {
        descriptor: Descriptor {
            key: RowKey {
                carousel: CarouselKey::LibraryMovies(Uuid::from_u128(id)),
                query: "fixture".into(),
            },
            title,
            kind,
        },
        top,
        height,
        measured: false,
    }
}
#[test]
fn unseen_library_measurement_work_is_bounded_and_templates_converge() {
    let loading = Kind::Status {
        label: "Loading titles…",
        retry: false,
    };
    let mut rows = (1..=10_000)
        .map(|id| section(id, "Movies", loading, id as f32 * 470., 440.))
        .collect::<Vec<_>>();
    assert_eq!(
        representatives(&rows, &(0.0..0.0)),
        vec![0],
        "one natural template, not 10,000 offscreen widgets"
    );
    for row in &mut rows {
        row.measured = true;
    }
    assert!(
        representatives(&rows, &(0.0..0.0)).is_empty(),
        "stationary unseen rows reuse native heights"
    );
    let mut variants = Vec::new();
    for title in [
        "Continue Watching",
        "Recently Added Movies",
        "Recently Added Series",
        "Recently Released Movies",
        "Recently Released Series",
        "Movies",
        "Series",
    ] {
        for kind in [
            loading,
            Kind::Status {
                label: "This row could not be loaded.",
                retry: true,
            },
            Kind::Status {
                label: "This row is still preparing.",
                retry: true,
            },
        ] {
            variants.push(section(
                variants.len() as u128 + 1,
                title,
                kind,
                0.,
                440.,
            ));
        }
    }
    let mut rounds = 0;
    while variants.iter().any(|row| !row.measured) {
        let selected = representatives(&variants, &(0.0..0.0));
        assert!(!selected.is_empty() && selected.len() <= demand::MAX_WINDOWS);
        let templates = selected
            .iter()
            .map(|index| variants[*index].descriptor.clone())
            .collect::<Vec<_>>();
        for row in &mut variants {
            if templates.iter().any(|d| same_template(d, &row.descriptor)) {
                row.measured = true;
            }
        }
        rounds += 1;
        assert!(rounds <= 3, "later templates must make progress");
    }
}
#[test]
fn expansion_retry_and_empty_omission_preserve_ready_pixels_and_focus_offsets()
{
    let loading = Kind::Status {
        label: "Loading titles…",
        retry: false,
    };
    let failed = Kind::Status {
        label: "This row could not be loaded.",
        retry: true,
    };
    let before = vec![
        section(1, "Movies", loading, 20., 63.),
        section(2, "Series", failed, 113., 101.),
        section(3, "Movies", Kind::Carousel { active: false }, 244., 440.),
    ];
    // First row resolves to a carousel while Retry compacts the second row.
    let after = vec![
        section(1, "Movies", Kind::Carousel { active: false }, 20., 440.),
        section(2, "Series", loading, 490., 63.),
        section(3, "Movies", Kind::Carousel { active: false }, 583., 440.),
    ];
    let active = &before[2].descriptor.key.carousel;
    let scroll = 260.;
    let moved = anchored_scroll(&before, &after, Some(active), scroll, 300.);
    assert_eq!(before[2].top - scroll, after[2].top - moved);
    let omitted = vec![
        section(2, "Series", loading, 20., 63.),
        section(3, "Movies", Kind::Carousel { active: false }, 113., 440.),
    ];
    let restored = anchored_scroll(&after, &omitted, Some(active), moved, 300.);
    assert_eq!(after[2].top - moved, omitted[1].top - restored);
    let mut focus = HomeFocusState::default();
    focus.ordered_keys = omitted
        .iter()
        .map(|row| row.descriptor.key.carousel.clone())
        .collect();
    focus.section_geometry = omitted.clone();
    focus.active_carousel = Some(active.clone());
    assert_eq!(focus.section_top_y(active), Some(113.));
    assert_eq!(focus.section_height(active), Some(440.));
    assert_eq!(
        focus.prev_key(),
        Some(omitted[0].descriptor.key.carousel.clone())
    );
    assert_eq!(
        anchored_scroll(&[], &after, None, 0., 900.),
        0.,
        "entry stays at the top"
    );
}

#[test]
fn measurement_cache_invalidates_width_font_and_retry_content_and_stays_bounded()
 {
    fn report(rows: Vec<MeasuredRow>) -> Report {
        Report {
            visit: Uuid::from_u128(1),
            generation: 1,
            width: 1000.,
            content_width: 992.,
            scale: 1.,
            title_size: 24.,
            subtitle_size: 20.,
            row_height: 390.,
            font: iced::Font::with_name("Inter"),
            font_version: font_version(),
            text_size: iced::Pixels(16.),
            rows,
        }
    }
    let loading = section(
        1,
        "Movies",
        Kind::Status {
            label: "Loading titles…",
            retry: false,
        },
        20.,
        63.,
    );
    let failed = section(
        1,
        "Movies",
        Kind::Status {
            label: "This row could not be loaded.",
            retry: true,
        },
        20.,
        101.,
    );
    let old = report(vec![MeasuredRow {
        descriptor: loading.descriptor.clone(),
        height: 63.,
    }]);
    let current = report(vec![MeasuredRow {
        descriptor: failed.descriptor.clone(),
        height: 101.,
    }]);
    assert!(!same_template(&loading.descriptor, &failed.descriptor));
    assert_eq!(merge(Some(old.clone()), current.clone()).rows.len(), 2);
    let mut resized = current.clone();
    resized.content_width = 800.;
    assert_eq!(
        merge(Some(old.clone()), resized).rows.len(),
        1,
        "wrapping width invalidates old heights"
    );
    let mut font = current.clone();
    font.font = iced::Font::MONOSPACE;
    assert_eq!(
        merge(Some(old.clone()), font).rows.len(),
        1,
        "native font identity invalidates old heights"
    );
    let mut visit = current.clone();
    visit.visit = Uuid::from_u128(2);
    assert_eq!(
        merge(Some(old), visit).rows.len(),
        1,
        "a new visit cannot inherit measurements"
    );
    let mut full = current;
    full.rows = (0..MAX_MEASUREMENT_CACHE)
        .map(|n| MeasuredRow {
            descriptor: Descriptor {
                title: Box::leak(format!("Title {n}").into_boxed_str()),
                ..loading.descriptor.clone()
            },
            height: 63.,
        })
        .collect();
    let merged = merge(
        Some(full),
        report(vec![MeasuredRow {
            descriptor: failed.descriptor,
            height: 101.,
        }]),
    );
    assert_eq!(merged.rows.len(), MAX_MEASUREMENT_CACHE);
}

/// Controlled Iced layout nodes exercise collection before cache compaction.
#[test]
fn all_visible_native_extents_are_observed_before_template_cache_compaction() {
    let mut top = 20.;
    let sections = (1..=200)
        .map(|id| {
            let active = id % 2 == 0;
            let height = if active { 650. } else { 645. };
            let row =
                section(id, "Movies", Kind::Carousel { active }, top, height);
            top += height + 45.;
            row
        })
        .collect::<Vec<_>>();
    let viewport = 0.0..top;
    assert!(representatives(&sections, &viewport).is_empty());
    let constructed = constructed_sections(&sections, &viewport);
    assert_eq!(
        constructed.len(),
        200,
        "visible layout must not inherit the extra offscreen cap"
    );
    let nodes = sections
        .iter()
        .map(|row| layout::Node::new(Size::new(1000., row.height)))
        .collect::<Vec<_>>();
    let measured = constructed
        .iter()
        .map(|index| (*index, sections[*index].descriptor.clone()))
        .collect::<Vec<_>>();
    let observed = observe_children(&measured, &nodes);
    assert_eq!(
        observed.len(),
        200,
        "native observation must not truncate at eight or 64 rows"
    );
    assert_eq!(
        observed.last().unwrap().descriptor,
        sections.last().unwrap().descriptor
    );
    assert_eq!(observed.last().unwrap().height, 650.);
    assert!(
        !same_template(&observed[0].descriptor, &observed[1].descriptor),
        "inactive and active duplicate titles have distinct extents"
    );
    let cache = merge(
        None,
        Report {
            visit: Uuid::from_u128(1),
            generation: 1,
            width: 1000.,
            content_width: 992.,
            scale: 1.5,
            title_size: 36.,
            subtitle_size: 30.,
            row_height: 575.,
            font: iced::Font::with_name("Inter"),
            font_version: font_version(),
            text_size: iced::Pixels(16.),
            rows: observed,
        },
    );
    assert_eq!(
        cache.rows.len(),
        2,
        "compact only after observing all visible native children"
    );
    assert_eq!(cache.rows[0].height, 645.);
    assert_eq!(cache.rows[1].height, 650.);
}
