//! Bounded observation of the current production Home; no cache/data injection.
use ferrex_core::player_prelude::{
    ImageRequest, ImageSize, LibraryId, MediaID,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::domains::ui::{
    home_rows::demand::RowKey,
    menu::{MenuButton, PosterMenuMessage},
    messages::UiMessage,
    shell_ui::Scope,
    tabs::{TabId, TabState},
    types::ViewState,
    views::{
        library_surface::card_summaries, virtual_carousel::types::CarouselKey,
    },
};
use crate::infra::{
    repository::QualifiedMediaQuery, shader_widgets::poster::PosterInstanceKey,
};
use crate::{common::messages::DomainMessage, state::State};

pub(crate) const MAX_ROWS: usize = 64;
pub(crate) const MAX_SNAPSHOT_BYTES: usize = 32 * 1024;

pub(crate) fn row() -> RowKey {
    RowKey {
        carousel: CarouselKey::Custom("ContinueWatching"),
        query: "home-v1".into(),
    }
}

pub(crate) fn canonical(
    state: &State,
    media: MediaID,
    library: LibraryId,
) -> bool {
    state
        .content_access
        .as_ref()
        .and_then(|grant| {
            state
                .domains
                .ui
                .state
                .repo_accessor
                .qualified_media(
                    grant,
                    None,
                    &[QualifiedMediaQuery {
                        media_id: media,
                        expected_library: Some(library),
                    }],
                )
                .ok()
        })
        .is_some_and(|lookup| {
            lookup.records.first().is_some_and(Option::is_some)
        })
}

pub(crate) fn poster(
    state: &State,
    media: MediaID,
    library: LibraryId,
) -> Option<PosterInstanceKey> {
    let rows = &state.domains.ui.state.home_rows.rows;
    let key = row();
    let member = rows.loaded(&key)?.members.iter().find(|member| {
        member.card.media_id == media && member.card.library_id == library
    })?;
    Some(member.poster_key(rows.visit(), key.carousel, &key.query))
}

pub(crate) fn action(
    state: &State,
    media: MediaID,
    library: LibraryId,
    button: MenuButton,
) -> Result<DomainMessage, String> {
    if observe(state, media, library)?["ready"] != true {
        return Err("current Continue card data is not ready".into());
    }
    let poster = poster(state, media, library)
        .ok_or("current Continue poster missing")?;
    Ok(DomainMessage::Ui(UiMessage::PosterMenu(
        PosterMenuMessage::ButtonClicked(poster, button),
    )))
}

/// These are real retained scroll IDs/offsets, copied only for native QA capture.
pub(crate) fn scrolls(state: &State) -> Vec<(iced::widget::Id, f32, f32)> {
    if state.domains.ui.state.scope != Scope::Home
        || !matches!(state.domains.ui.state.view, ViewState::Library)
    {
        return vec![];
    }
    let Some(TabState::Home(tab)) = state.tab_manager.get_tab(TabId::Home)
    else {
        return vec![];
    };
    let mut result =
        vec![(tab.focus.scrollable_id.clone(), 0.0, tab.focus.scroll_y)];
    for key in tab.focus.ordered_keys.iter().take(MAX_ROWS) {
        if let Some(vc) = state.domains.ui.state.carousel_registry.get(key) {
            result.push((vc.scrollable_id.clone(), vc.scroll_x, 0.0));
        }
    }
    result
}

pub(crate) fn observe(
    state: &State,
    media: MediaID,
    library: LibraryId,
) -> Result<Value, String> {
    let is_home = state.domains.ui.state.scope == Scope::Home
        && matches!(state.domains.ui.state.view, ViewState::Library);
    if !is_home {
        return Ok(json!({"ready":false,"is_home":false}));
    }
    let rows = &state.domains.ui.state.home_rows.rows;
    let Some(TabState::Home(tab)) = state.tab_manager.get_tab(TabId::Home)
    else {
        return Ok(json!({"ready":false}));
    };
    if tab.focus.section_geometry.len() > MAX_ROWS
        || tab.focus.ordered_keys.len() > MAX_ROWS
    {
        return Err("QA Home row observation bound exceeded".into());
    }
    let key = row();
    let loaded = rows.loaded(&key);
    let located = loaded.and_then(|window| {
        window
            .members
            .iter()
            .enumerate()
            .find(|(_, member)| {
                member.card.media_id == media
                    && member.card.library_id == library
            })
            .and_then(|(offset, member)| {
                window
                    .window
                    .range
                    .start
                    .checked_add(offset)
                    .map(|index| (index, member))
            })
    });
    let member = located.map(|(_, member)| member);
    let summary = card_summaries::lookup(state, media, Some(library))
        .and_then(|c| c.summary);
    if summary
        .as_ref()
        .is_some_and(|s| s.title.is_empty() || s.title.len() > 512)
    {
        return Err("QA summary title bound exceeded".into());
    }
    let poster_loaded = summary
        .as_ref()
        .and_then(|s| s.poster_iid)
        .is_some_and(|iid| {
            state.image_service.is_loaded(&ImageRequest::new(
                iid,
                ImageSize::Poster(
                    state.domains.settings.display.library_poster_quality,
                ),
            ))
        });
    let geometry = tab
        .focus
        .section_geometry
        .iter()
        .map(|s| {
            json!({
                "key":format!("{:?}",s.descriptor.key.carousel), "top":s.top,
                "height":s.height, "measured":s.measured,
            })
        })
        .collect::<Vec<_>>();
    let continue_geometry = tab
        .focus
        .section_geometry
        .iter()
        .find(|s| s.descriptor.key == key);
    let card_position = located.and_then(|(index, _)| {
        let window = loaded?;
        let vc = state.domains.ui.state.carousel_registry.get(&key.carousel)?;
        let geometry = continue_geometry?;
        let viewport = CardViewport {
            index, total: window.total, constructed: vc.visible_range.clone(),
            width: vc.item_width, spacing: vc.item_spacing,
            x: vc.scroll_x, viewport_width: vc.viewport_width,
            top: geometry.top, height: geometry.height,
            y: tab.focus.scroll_y, viewport_height: tab.focus.viewport_height,
            measured: geometry.measured,
        };
        Some(json!({"index":index,"total":window.total,
            "left":index as f64 * (vc.item_width as f64 + vc.item_spacing as f64) - vc.scroll_x as f64,
            "width":vc.item_width,"viewport_width":vc.viewport_width,
            "retained_full_card_and_section_visible":vc.total_items == window.total && viewport.fully_visible(),
            "constructed":vc.total_items == window.total && vc.visible_range.contains(&index),
            "section_measured":geometry.measured,
            "boundary":"retained registry metrics only; native viewport is observed separately"}))
    });
    let horizontal = tab.focus.ordered_keys.iter().filter_map(|key| {
        state.domains.ui.state.carousel_registry.get(key).map(|vc| json!({
            "key":format!("{key:?}"),"x":vc.scroll_x,"first":vc.visible_range.start,
            "end":vc.visible_range.end,"viewport":vc.viewport_width,
        }))
    }).collect::<Vec<_>>();
    let history = format!("{:?}", state.domains.ui.state.navigation_history);
    if history.len() > 8192 {
        return Err("QA history bound exceeded".into());
    }
    let origin = json!({"visit":rows.visit(), "tab":format!("{:?}",state.tab_manager.active_tab_id()),
        "history_depth":state.domains.ui.state.navigation_history.len(),
        "history_sha256":format!("{:x}",Sha256::digest(history.as_bytes())),
        "active":format!("{:?}",tab.focus.active_carousel),
        "keyboard_active":format!("{:?}",state.domains.ui.state.carousel_focus.keyboard_active_key),
        "scroll_y":tab.focus.scroll_y,"horizontal":horizontal,"geometry":geometry});
    let ready = is_home
        && card_summaries::home_support(state) == Some(true)
        && rows.stamp().is_some()
        && member.is_some()
        && poster_loaded
        && card_position.as_ref().is_some_and(|p| {
            p["constructed"] == true && p["section_measured"] == true
        })
        && tab
            .focus
            .section_geometry
            .iter()
            .filter(|g| {
                g.top < tab.focus.scroll_y + tab.focus.viewport_height
                    && g.top + g.height > tab.focus.scroll_y
            })
            .all(|g| g.measured);
    let observation = json!({"ready":ready,"is_home":is_home,
        "capability":card_summaries::home_support(state),"generation":rows.generation(),
        "stamp":rows.stamp(),"origin":origin,"poster_loaded":poster_loaded,
        "card_position":card_position,
        "image_authority_epoch":state.image_service.authority_epoch(),
        "member":member.map(|m|json!({"media":m.card.media_id,"library":m.card.library_id,
            "poster_instance":m.poster_key(rows.visit(),key.carousel.clone(),&key.query).item_identity,
            "playback_media":m.playback.as_ref().map(|p|p.identity.media_id),
            "playback_library":m.playback.as_ref().map(|p|p.identity.library_id),
            "resume_seconds":m.playback.as_ref().and_then(|p|p.position_seconds)})),
        "summary":summary.map(|s|json!({"title":s.title,"year":s.year,
            "poster_iid":s.poster_iid,"backdrop_iid":s.backdrop_iid})),
    });
    if serde_json::to_vec(&observation)
        .map_err(|_| "QA Home encoding")?
        .len()
        > MAX_SNAPSHOT_BYTES
    {
        return Err("QA Home snapshot bound exceeded".into());
    }
    Ok(observation)
}

/// Retained-geometry check for the headless capture stage only. The registry
/// viewport is an estimate and cannot establish live window card visibility.
/// The live probe instead requires the separate read-only native operation.
struct CardViewport {
    index: usize,
    total: usize,
    constructed: std::ops::Range<usize>,
    width: f32,
    spacing: f32,
    x: f32,
    viewport_width: f32,
    top: f32,
    height: f32,
    y: f32,
    viewport_height: f32,
    measured: bool,
}
impl CardViewport {
    fn fully_visible(&self) -> bool {
        if !self.measured
            || self.index >= self.total
            || !self.constructed.contains(&self.index)
            || [
                self.width,
                self.spacing,
                self.x,
                self.viewport_width,
                self.top,
                self.height,
                self.y,
                self.viewport_height,
            ]
            .iter()
            .any(|v| !v.is_finite())
            || self.width <= 0.0
            || self.height <= 0.0
            || self.viewport_width <= 0.0
            || self.viewport_height <= 0.0
            || self.spacing < 0.0
            || self.x < 0.0
            || self.y < 0.0
        {
            return false;
        }
        let left = self.index as f64
            * (self.width as f64 + self.spacing as f64)
            - self.x as f64;
        left >= 0.0
            && left + self.width as f64 <= self.viewport_width as f64
            && self.top >= self.y
            && self.top as f64 + self.height as f64
                <= self.y as f64 + self.viewport_height as f64
    }
}

/// Exact identities/history/focus, with subpixel tolerance for native geometry.
pub(crate) fn same_origin(expected: &Value, actual: &Value) -> bool {
    fn same(a: &Value, b: &Value) -> bool {
        match (a, b) {
            (Value::Number(a), Value::Number(b))
                if a.is_i64() || a.is_u64() || b.is_i64() || b.is_u64() =>
            {
                a == b
            }
            (Value::Number(a), Value::Number(b)) => {
                a.as_f64().zip(b.as_f64()).is_some_and(|(a, b)| {
                    a.is_finite() && b.is_finite() && (a - b).abs() <= 0.75
                })
            }
            (Value::Array(a), Value::Array(b)) => {
                a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(a, b))
            }
            (Value::Object(a), Value::Object(b)) => {
                a.len() == b.len()
                    && a.iter()
                        .all(|(k, a)| b.get(k).is_some_and(|b| same(a, b)))
            }
            _ => a == b,
        }
    }
    expected.is_object() && actual.is_object() && same(expected, actual)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn visible_row_and_cached_overscan_member_do_not_prove_visible_card() {
        let mut view = CardViewport {
            index: 2,
            total: 10,
            constructed: 0..5,
            width: 100.0,
            spacing: 10.0,
            x: 0.0,
            viewport_width: 210.0,
            top: 20.0,
            height: 300.0,
            y: 0.0,
            viewport_height: 900.0,
            measured: true,
        };
        assert!(!view.fully_visible()); // Exact member is only in overscan.
        view.x = 220.0;
        assert!(view.fully_visible());
        view.x = 221.0;
        assert!(!view.fully_visible()); // Clipped card, despite construction.
        view.x = 220.0;
        view.y = 30.0;
        assert!(!view.fully_visible()); // Intersecting section is insufficient.
    }
    #[test]
    fn card_visibility_rejects_unconstructed_unmeasured_or_invalid_geometry() {
        let mut view = CardViewport {
            index: 4,
            total: 10,
            constructed: 3..6,
            width: 100.0,
            spacing: 10.0,
            x: 440.0,
            viewport_width: 210.0,
            top: 20.0,
            height: 300.0,
            y: 0.0,
            viewport_height: 900.0,
            measured: true,
        };
        assert!(view.fully_visible()); // A nonzero loaded window keeps global index.
        view.constructed = 0..4;
        assert!(!view.fully_visible());
        view.constructed = 3..6;
        view.measured = false;
        assert!(!view.fully_visible());
        view.measured = true;
        view.viewport_width = f32::NAN;
        assert!(!view.fully_visible());
    }
    #[test]
    fn exact_back_origin_rejects_identity_history_focus_and_member_changes() {
        let origin = json!({"visit":"v1","history_depth":2,"history_sha256":"h1",
            "active":"Continue","horizontal":[{"first":1,"x":17.25}],
            "scroll_y":40.0});
        for changed in [
            json!({"visit":"v2"}),
            json!({"history_depth":3}),
            json!({"history_sha256":"h2"}),
            json!({"active":"Library"}),
            json!({"horizontal":[{"first":2,"x":17.25}]}),
        ] {
            let mut actual = origin.clone();
            for (key, value) in changed.as_object().unwrap() {
                actual[key] = value.clone();
            }
            assert!(!same_origin(&origin, &actual));
        }
    }
    #[test]
    fn exact_back_allows_only_subpixel_geometry_drift_and_rejects_missing_fields()
     {
        let origin =
            json!({"scroll_y":40.25,"horizontal":[{"x":17.25,"first":1}]});
        assert!(same_origin(
            &origin,
            &json!({"scroll_y":40.75,
            "horizontal":[{"x":17.75,"first":1}]})
        ));
        assert!(!same_origin(
            &origin,
            &json!({"scroll_y":41.25,
            "horizontal":[{"x":17.25,"first":1}]})
        ));
        assert!(!same_origin(&origin, &json!({"scroll_y":40.25})));
    }
}
