//! Shared adaptive detail-view primitives.
//!
//! The detail module is split into three layers:
//!
//! - [`model`] defines repository-free render data for movie, series, season,
//!   and episode detail routes.
//! - [`layout`] resolves a pure viewport/scale/interface-mode plan using the
//!   centralized size provider and scaled layout values, including the 10-foot
//!   layout composition.
//! - [`typography`] maps global font/spacing tokens to semantic detail text
//!   roles, readable measures, overflow budgets, and composition-specific
//!   alignment strategies.
//! - [`components`] renders reusable Iced hero, metadata, action, section,
//!   relationship, empty-state, and backdrop controls from the model and plan.

pub mod components;
pub mod layout;
pub mod model;
pub(crate) mod page;
pub mod typography;

const DESKTOP_DETAIL_SCROLLABLE_ID: &str = "ferrex.detail.desktop.scrollable";

/// Return the stable desktop detail-page scrollable id used by deterministic
/// screenshot presets to restore top and below-hero review states.
pub fn desktop_detail_scrollable_id() -> iced::widget::Id {
    iced::widget::Id::new(DESKTOP_DETAIL_SCROLLABLE_ID)
}

/// The ground of a title page on the desktop. It lies behind the view and not
/// behind the page, so that it does not end where a short page does.
pub(crate) fn ground(_: &iced::Theme) -> iced::widget::container::Style {
    let ground = ferrex_player_kit::tone::PANEL.scale_alpha(0.42);
    iced::widget::container::Style::default().background(ground)
}

/// The foreground, virtual rails and theater backdrop all share this
/// geometry. Rail preparation can run *before* navigation, while Browse
/// still owns a two-row toolbar, so measure the destination header here.
pub(crate) fn layout_for_state(
    state: &crate::state::State,
    aspect: DetailArtAspect,
) -> DetailLayoutPlan {
    let ui = &state.domains.ui.state;
    let width = if state.interface_mode.is_tenfoot() {
        super::tenfoot::content_width(state)
    } else {
        state.window_size.width
    };
    solve_detail_layout_with_sizes(
        DetailLayoutInput::from_runtime(
            width,
            state.window_size.height,
            super::header::detail_height(state),
            state.interface_mode,
            &ui.size_provider,
            &ui.scaled_layout,
        )
        .with_hero_art_aspect(aspect),
        &ui.size_provider,
    )
}

pub use components::{
    DetailActionSurfaceMode, DetailForegroundSurface,
    DetailForegroundSurfaceTokens, DetailRegisteredRailAdapter,
    DetailStageSectionRenderState, detail_action_surface_mode,
    detail_foreground_surface_tokens, detail_stage_section_render_state,
    registered_detail_rail_adapters, view_action_cluster,
    view_backdrop_controls, view_cast_band, view_cast_section,
    view_detail_hero, view_detail_media_rail_card, view_detail_stage,
    view_detail_stage_with_registered_rails, view_empty_stage,
    view_empty_state, view_fact_panel, view_fact_ribbon, view_hero_art,
    view_metadata_pills, view_metadata_ribbons, view_notice_slab,
    view_overview_section, view_projection_shelf, view_registered_cast_band,
    view_registered_relationship_rail, view_registered_relationship_rail_deck,
    view_relationship_rail, view_relationship_rail_deck, view_section,
    view_sections, view_stage_hero, view_stage_section, view_stage_sections,
    view_technical_ribbon, view_technical_section,
};
pub use layout::{
    DetailActionClusterLayout, DetailArtAspect, DetailArtLayout,
    DetailBackdropLayout, DetailComposition, DetailControlShelf,
    DetailForegroundLayout, DetailForegroundRect, DetailForegroundStage,
    DetailHeroArtAnchor, DetailInterfaceMode, DetailLayoutInput,
    DetailLayoutPlan, DetailRailDeckLayout, DetailRailLayout,
    DetailRailMetrics, DetailRailScrollbarPolicy, DetailRailVariantMetrics,
    DetailReadableCopyLobe, DetailSafeGutters, DetailSectionBandLayout,
    DetailSectionGridLayout, DetailSurfaceIntensityTokens,
    DetailTheaterPlateLayout, DetailTheaterPlateRect, solve_detail_layout,
    solve_detail_layout_from_runtime, solve_detail_layout_with_sizes,
};
pub use model::{
    DetailAction, DetailActionMenuItem, DetailActionRole, DetailArtwork,
    DetailBackdropControl, DetailCastMember, DetailCastSection,
    DetailContentKind, DetailEmptyState, DetailFact, DetailFactPanel,
    DetailMediaRail, DetailMediaRailItem, DetailMetadataImportance,
    DetailMetadataKind, DetailMetadataPill, DetailNotice,
    DetailOverviewSection, DetailPageModel, DetailRailActivationPolicy,
    DetailRailCardVariant, DetailRailImageRequestKind, DetailRailItem,
    DetailRailKind, DetailRelationshipRail, DetailSection, DetailTechnicalItem,
    DetailTechnicalSection, DetailTone, prioritize_metadata_items,
};
pub use typography::{
    DetailCaptionBudgets, DetailColorIntent, DetailFactLayoutMode,
    DetailTextAlignment, DetailTextMetrics, DetailTextOverflow, DetailTextRole,
    DetailTextStyle, DetailTypography, DetailTypographyInput,
};

/// The page of a title that this device does not hold. `heading` is for one
/// that is gone, which nobody can say of an episode before its series is here.
pub(crate) fn absent(
    state: &crate::state::State,
    series: Option<ferrex_model::SeriesID>,
    heading: &'static str,
) -> iced::Element<'static, crate::domains::ui::messages::UiMessage> {
    use crate::domains::library::series::{self, SeriesStatus};
    use ferrex_player_kit::{Icon, action, empty, failed, loading};
    let kit = &state.domains.ui.state.size_provider.kit();
    let page = match series.map(|series| series::status(state, series)) {
        Some(SeriesStatus::Loading | SeriesStatus::NotLoaded) => loading(
            kit,
            "Loading the series…",
            "This page opens as soon as it arrives.",
        ),
        Some(SeriesStatus::Failed) => failed(
            kit,
            "The series did not load",
            "Ferrex keeps trying while this page is open.",
        ),
        Some(SeriesStatus::Loaded) | None => empty(
            kit,
            Icon::Film,
            heading,
            "It may turn up again once your library is refreshed.",
        ),
    };
    page::recovery_actions()
        .into_iter()
        .fold(page, |page, way| {
            page.action(
                action(kit, way.label)
                    .id(way.id)
                    .on_press_maybe(way.on_press),
            )
        })
        .into()
}

pub(crate) fn unavailable(
    state: &crate::state::State,
    heading: &'static str,
) -> iced::Element<'static, crate::domains::ui::messages::UiMessage> {
    absent(state, None, heading)
}
