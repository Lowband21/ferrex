use std::{
    collections::{HashMap, HashSet, hash_map::DefaultHasher},
    hash::{Hash, Hasher},
};

use crate::{
    common::{
        focus::SpatialDirection,
        messages::{DomainMessage, DomainUpdateResult},
    },
    domains::{
        media::selectors,
        ui::{
            messages::UiMessage,
            playback_ui::PlaybackMessage,
            shell_ui::UiShellMessage,
            theme,
            views::{
                detail::{
                    DetailArtAspect, DetailArtwork, DetailColorIntent,
                    DetailFact, DetailFactLayoutMode, DetailFactPanel,
                    DetailForegroundSurface, DetailForegroundSurfaceTokens,
                    DetailInterfaceMode, DetailLayoutInput, DetailLayoutPlan,
                    DetailMediaRail, DetailMediaRailItem,
                    DetailRailActivationPolicy, DetailRailCardVariant,
                    DetailRailKind, DetailRailMetrics, DetailSection,
                    DetailTextAlignment, DetailTextOverflow, DetailTextRole,
                    DetailTextStyle, DetailTone,
                    detail_foreground_surface_tokens,
                    solve_detail_layout_with_sizes, view_stage_sections,
                },
                virtual_carousel::types::CarouselKey,
            },
            widgets::image_for,
        },
    },
    infra::{
        design_tokens::SizeProvider,
        shader_widgets::poster::{
            PosterFace, PosterInstanceKey, animation::AnimationBehavior,
        },
    },
    state::State,
};

use super::components::measure::{self, LayoutWitness};
use ferrex_core::player_prelude::{
    EpisodeID, ImageSize, Media, MediaID, MediaIDLike, MovieID, MovieLike,
    Priority, SeasonID, SeriesID, SeriesLike,
};
use iced::{
    Background, Border, Color, Element, Length, Shadow, Task, Theme, Vector,
    alignment,
    widget::{
        Column, Row, button, column, container, operation::scroll_to, row,
        scrollable, text,
    },
};
use uuid::Uuid;

const HERO_STILL_ASPECT: f32 = 16.0 / 9.0;
const HERO_STILL_MAX_CONTENT_FRACTION: f32 = 0.42;
const POSTER_CARD_ASPECT: f32 = 2.0 / 3.0;
const TWO_ROW_PANEL_ROWS: usize = 2;
const HERO_MIN_SIDE_COPY_EMS: f32 = 8.0;

// Test-only work counters: each thread observes only its own reducers, so
// parallel tests cannot disturb each other's counts.
#[cfg(test)]
thread_local! {
    static DETAIL_DATA_BUILDS: std::cell::Cell<usize> =
        const { std::cell::Cell::new(0) };
    static DETAIL_PLAN_SOLVES: std::cell::Cell<usize> =
        const { std::cell::Cell::new(0) };
}

fn tenfoot_detail_layout_plan(state: &State) -> DetailLayoutPlan {
    #[cfg(test)]
    DETAIL_PLAN_SOLVES.with(|count| count.set(count.get() + 1));
    let sizes = &state.domains.ui.state.size_provider;
    let mut plan = solve_detail_layout_with_sizes(
        DetailLayoutInput::from_runtime(
            state.window_size.width,
            state.window_size.height,
            super::header_height(state),
            DetailInterfaceMode::TenFoot,
            &state.domains.ui.state.size_provider,
            &state.domains.ui.state.scaled_layout,
        )
        .with_hero_art_aspect(tenfoot_detail_art_aspect(state)),
        sizes,
    );
    // Resolve couch roles here so the ordinary native detail plan is unchanged.
    plan.typography.fact_label.size = sizes.scale_font(22.0);
    plan.typography.fact_value.size = sizes.scale_font(24.0);
    plan.typography.cast_name.size = sizes.scale_font(22.0);
    plan.typography.cast_role.size = sizes.scale_font(20.0);
    plan.typography.rail_title.size = sizes.scale_font(22.0);
    plan.typography.rail_subtitle.size = sizes.scale_font(20.0);
    for style in [
        &mut plan.typography.fact_label,
        &mut plan.typography.fact_value,
        &mut plan.typography.cast_name,
        &mut plan.typography.cast_role,
        &mut plan.typography.rail_title,
        &mut plan.typography.rail_subtitle,
    ] {
        style.line_height = 1.2;
        style.overflow = DetailTextOverflow::Wrap;
    }
    plan.typography.cast_name.alignment = DetailTextAlignment::Center;
    plan.typography.cast_role.alignment = DetailTextAlignment::Center;
    let label_width = sizes
        .scale(240.0)
        .min(plan.typography.metrics.overview_measure * 0.4)
        .max(1.0);
    let fact_measure = plan.typography.metrics.overview_measure;
    let value_width = (fact_measure - label_width - sizes.spacing.sm).max(1.0);
    // Reconsider the shared row mode after resolving couch typography: narrow
    // columns must not split ordinary labels and words into letter tails.
    if label_width < plan.typography.fact_label.size * 7.0
        || value_width < plan.typography.fact_value.size * 14.0
    {
        plan.typography.metrics.fact_layout_mode =
            DetailFactLayoutMode::Stacked;
        plan.typography.metrics.fact_label_width = fact_measure;
        plan.typography.fact_label.measure = fact_measure;
        plan.typography.fact_value.measure = fact_measure;
    } else {
        plan.typography.metrics.fact_label_width = label_width;
        plan.typography.fact_label.measure = label_width;
        plan.typography.fact_value.measure = value_width;
    }
    if let Some((_, _, _, _, height)) =
        state.domains.ui.state.tenfoot_detail.hero_measure.filter(
            |(media, width, viewport_height, scale, _)| {
                Some(*media) == detail_media(state)
                    && *width == plan.content_width.to_bits()
                    && *viewport_height == plan.viewport_height.to_bits()
                    && *scale == plan.scale.to_bits()
            },
        )
    {
        plan.backdrop.height = plan.backdrop.height.max(height);
    }
    plan
}

fn tenfoot_detail_art_aspect(state: &State) -> DetailArtAspect {
    if matches!(
        state.domains.ui.state.view,
        crate::domains::ui::types::ViewState::EpisodeDetail { .. }
    ) {
        DetailArtAspect::Still
    } else {
        DetailArtAspect::Poster
    }
}

fn hero_padding(plan: &DetailLayoutPlan) -> f32 {
    (plan.page_padding_y * 0.55)
        .min(plan.available_height * 0.028)
        .clamp(16.0, 30.0)
}

fn hero_height(plan: &DetailLayoutPlan) -> f32 {
    plan.backdrop
        .height
        .max(plan.hero_art.height + hero_padding(plan) * 2.0)
}

#[cfg(test)]
fn panel_rows(plan: &DetailLayoutPlan) -> usize {
    panel_rows_for_metrics(
        plan.rail.metrics_for(DetailRailCardVariant::StillWide),
    )
}

fn panel_rows_for_metrics(metrics: DetailRailMetrics) -> usize {
    metrics.visible_rows.max(1)
}

fn panel_body_padding(plan: &DetailLayoutPlan) -> f32 {
    (plan.rail.gap * 1.2).clamp(14.0, 24.0)
}

fn panel_band_padding(plan: &DetailLayoutPlan) -> f32 {
    let tokens = tenfoot_surface_tokens(
        plan,
        DetailForegroundSurface::RailBand,
        DetailTone::Neutral,
    );
    (plan.section_grid.gap * tokens.padding_scale).clamp(16.0, 28.0)
}

fn action_shelf_padding(plan: &DetailLayoutPlan) -> f32 {
    let tokens = tenfoot_surface_tokens(
        plan,
        DetailForegroundSurface::ControlShelf,
        DetailTone::Neutral,
    );
    (plan.action_cluster.gap * tokens.padding_scale).clamp(8.0, 16.0)
}

fn panel_header_height(plan: &DetailLayoutPlan) -> f32 {
    (plan.action_cluster.button_height * 0.67).clamp(38.0, 54.0)
}

fn panel_header_body_gap(plan: &DetailLayoutPlan) -> f32 {
    (plan.section_grid.gap * 0.66).clamp(10.0, 18.0)
}

fn panel_body_height_for_metrics(
    plan: &DetailLayoutPlan,
    metrics: DetailRailMetrics,
) -> f32 {
    let rows = panel_rows_for_metrics(metrics);
    rows as f32 * metrics.card_height
        + rows.saturating_sub(1) as f32 * metrics.gap
        + panel_body_padding(plan) * 2.0
}

fn panel_height_for_metrics(
    plan: &DetailLayoutPlan,
    metrics: DetailRailMetrics,
) -> f32 {
    panel_band_padding(plan) * 2.0
        + panel_header_height(plan)
        + panel_header_body_gap(plan)
        + panel_body_height_for_metrics(plan, metrics)
}

#[cfg(test)]
fn panel_height(plan: &DetailLayoutPlan) -> f32 {
    panel_height_for_metrics(
        plan,
        plan.rail.metrics_for(DetailRailCardVariant::StillWide),
    )
}

fn scroll_follow_margin(plan: &DetailLayoutPlan) -> f32 {
    (plan.page_padding_y * 0.82).clamp(28.0, 56.0)
}

fn tenfoot_surface_tokens(
    plan: &DetailLayoutPlan,
    surface: DetailForegroundSurface,
    tone: DetailTone,
) -> DetailForegroundSurfaceTokens {
    detail_foreground_surface_tokens(plan, surface, tone)
}

fn detail_text_color(intent: DetailColorIntent) -> Color {
    match intent {
        DetailColorIntent::Primary => theme::MediaServerTheme::TEXT_PRIMARY,
        DetailColorIntent::Secondary => theme::MediaServerTheme::TEXT_SECONDARY,
        DetailColorIntent::Subdued => theme::MediaServerTheme::TEXT_SUBDUED,
        DetailColorIntent::Dimmed => theme::MediaServerTheme::TEXT_DIMMED,
        DetailColorIntent::Accent => theme::MediaServerTheme::ACCENT,
        DetailColorIntent::Success => theme::MediaServerTheme::SUCCESS,
        DetailColorIntent::Warning => theme::MediaServerTheme::WARNING,
        DetailColorIntent::Error => theme::MediaServerTheme::ERROR,
    }
}

fn text_alignment(alignment: DetailTextAlignment) -> alignment::Horizontal {
    match alignment {
        DetailTextAlignment::Start => alignment::Horizontal::Left,
        DetailTextAlignment::Center => alignment::Horizontal::Center,
        DetailTextAlignment::End => alignment::Horizontal::Right,
    }
}

fn text_wrapping(style: DetailTextStyle) -> iced::widget::text::Wrapping {
    match style.overflow {
        DetailTextOverflow::SingleLineEllipsis
        | DetailTextOverflow::HorizontalScroll => {
            iced::widget::text::Wrapping::None
        }
        DetailTextOverflow::Wrap | DetailTextOverflow::MultiLine { .. } => {
            iced::widget::text::Wrapping::WordOrGlyph
        }
    }
}

fn text_budget_height(style: DetailTextStyle) -> Option<f32> {
    style
        .max_lines()
        .map(|lines| style.line_height_px() * f32::from(lines))
}

fn with_text_measure(
    mut style: DetailTextStyle,
    measure: f32,
) -> DetailTextStyle {
    style.measure = style.measure.min(measure.max(1.0)).max(1.0);
    style
}

fn role_text_style(
    plan: &DetailLayoutPlan,
    role: DetailTextRole,
    measure: f32,
) -> DetailTextStyle {
    with_text_measure(plan.typography.role(role), measure)
}

fn title_revision(title: &str) -> u64 {
    let mut hash = DefaultHasher::new();
    title.hash(&mut hash);
    hash.finish()
}
fn title_page_height(plan: &DetailLayoutPlan) -> f32 {
    let available = (plan.available_height - 8.0 * plan.scale).max(1.0);
    let line = plan.typography.hero_title.line_height_px().max(1.0);
    ((available / line).floor().max(1.0) * line).min(available)
}

fn styled_text<'a>(
    content: impl Into<String>,
    style: DetailTextStyle,
) -> text::Text<'a> {
    text(content.into())
        .size(style.size)
        .line_height(style.line_height)
        .color(detail_text_color(style.color_intent))
        .align_x(text_alignment(style.alignment))
        .wrapping(text_wrapping(style))
}

fn budgeted_text<'a>(
    content: impl Into<String>,
    style: DetailTextStyle,
    width: Length,
) -> Element<'a, UiMessage> {
    let height = text_budget_height(style);
    let mut label = styled_text(content, style).width(width);
    if let Some(height) = height {
        label = label.height(Length::Fixed(height));
    }

    let mut wrapper = container(label).width(width);
    if let Some(height) = height {
        wrapper = wrapper.height(Length::Fixed(height)).clip(true);
    }
    wrapper.into()
}

struct HeroCopyLayout {
    stacked: bool,
    width: f32,
}

fn hero_copy_layout(
    image: &DetailImage,
    plan: &DetailLayoutPlan,
) -> HeroCopyLayout {
    let (image_width, _) = hero_image_size(image, plan);
    let inner_width = (plan.content_width - hero_padding(plan) * 2.0).max(1.0);
    let side_width = (inner_width - image_width - plan.hero_gap).max(1.0);
    // This decision uses resolved geometry/font size, never the measured title
    // height: reflowing the title must not flip the composition back and forth.
    let stacked =
        side_width < plan.typography.hero_title.size * HERO_MIN_SIDE_COPY_EMS;
    HeroCopyLayout {
        stacked,
        width: if stacked {
            inner_width
        } else {
            side_width.min(plan.typography.metrics.hero_copy_width)
        },
    }
}

fn action_button_padding(plan: &DetailLayoutPlan) -> [f32; 2] {
    [
        (plan.action_cluster.button_height * 0.14).clamp(8.0, 12.0),
        (plan.action_cluster.gap * 1.8).clamp(16.0, 24.0),
    ]
}

fn action_button_text_measure(plan: &DetailLayoutPlan) -> f32 {
    let [_, horizontal] = action_button_padding(plan);
    (plan.action_cluster.button_width - horizontal * 2.0).max(1.0)
}

fn action_text_spacing(plan: &DetailLayoutPlan) -> f32 {
    plan.typography
        .action_subtitle
        .spacing_after
        .min(plan.typography.action_label.spacing_after)
        .clamp(2.0, 8.0)
}

fn action_label_style_for_focus(
    plan: &DetailLayoutPlan,
    focused: bool,
) -> DetailTextStyle {
    role_text_style(
        plan,
        if focused {
            DetailTextRole::TenFootFocusLabel
        } else {
            DetailTextRole::ActionLabel
        },
        action_button_text_measure(plan),
    )
}

fn action_subtitle_style(plan: &DetailLayoutPlan) -> DetailTextStyle {
    role_text_style(
        plan,
        DetailTextRole::ActionSubtitle,
        action_button_text_measure(plan),
    )
}

fn panel_header_title_style(plan: &DetailLayoutPlan) -> DetailTextStyle {
    let mut style = role_text_style(
        plan,
        DetailTextRole::SectionTitle,
        plan.typography.metrics.overview_measure * 0.48,
    );
    style.size = (28.0 * plan.scale).round();
    style.overflow = DetailTextOverflow::SingleLineEllipsis;
    style
}

fn panel_header_caption_style(plan: &DetailLayoutPlan) -> DetailTextStyle {
    let mut style = role_text_style(
        plan,
        DetailTextRole::Metadata,
        plan.typography.metrics.overview_measure * 0.24,
    );
    style.size = (20.0 * plan.scale).round();
    style.overflow = DetailTextOverflow::SingleLineEllipsis;
    style.alignment = DetailTextAlignment::Start;
    style
}

fn panel_empty_message_style(plan: &DetailLayoutPlan) -> DetailTextStyle {
    let mut style = role_text_style(
        plan,
        DetailTextRole::NoticeBody,
        (plan.content_width - panel_body_padding(plan) * 2.0).max(1.0),
    );
    style.color_intent = DetailColorIntent::Secondary;
    style
}

fn tenfoot_poster_panel_metrics(
    plan: &DetailLayoutPlan,
    base: DetailRailMetrics,
) -> DetailRailMetrics {
    let card_width = (plan.rail.card_width * 0.72)
        .clamp(220.0 * plan.scale, 252.0 * plan.scale)
        .min(plan.content_width)
        .max(1.0);
    let art_height = (card_width / POSTER_CARD_ASPECT).max(1.0);
    let text_zone_height = panel_caption_height(plan);
    let card_height = art_height + text_zone_height;

    DetailRailMetrics {
        art_width: card_width,
        art_height,
        card_width,
        card_height,
        stride: card_width + base.gap,
        text_zone_height,
        scroll_height: card_height,
        visible_rows: 1,
        ..base
    }
}

fn panel_caption_height(plan: &DetailLayoutPlan) -> f32 {
    // Reserve a title/meta line and the factory's art/caption and caption-row
    // gaps. Natural wrapping and PanelBandMeasured own any additional height.
    plan.typography.rail_title.line_height_px()
        + plan.typography.rail_subtitle.line_height_px()
        + plan.typography.rail_title.spacing_after * 2.0
}

fn panel_metrics_for_id(
    panel: &TenFootDetailPanelId,
    plan: &DetailLayoutPlan,
) -> DetailRailMetrics {
    let base = plan.rail.metrics_for(panel.card_variant());
    match panel.card_variant() {
        DetailRailCardVariant::Poster => {
            tenfoot_poster_panel_metrics(plan, base)
        }
        DetailRailCardVariant::StillWide => {
            let text_zone_height = panel_caption_height(plan);
            let card_height = base.art_height + text_zone_height;
            DetailRailMetrics {
                text_zone_height,
                card_height,
                scroll_height: card_height,
                ..base
            }
        }
        DetailRailCardVariant::Profile => {
            let text_zone_height = plan.typography.cast_name.line_height_px()
                + plan.typography.cast_role.line_height_px()
                + 28.0 * plan.scale;
            let card_height = base.art_height + text_zone_height;
            DetailRailMetrics {
                text_zone_height,
                card_height,
                scroll_height: card_height,
                ..base
            }
        }
    }
}

fn panel_needs_compact_cards(
    panel: &TenFootDetailPanel,
    plan: &DetailLayoutPlan,
) -> bool {
    !matches!(panel.id, TenFootDetailPanelId::Credits(_, _))
        && panel_height_for_metrics(plan, panel_metrics_for_id(&panel.id, plan))
            > plan.available_height
}

fn panel_needs_heading_reading(
    panel: &TenFootDetailPanel,
    plan: &DetailLayoutPlan,
) -> bool {
    panel_height_for_metrics(plan, panel_metrics_for_panel(panel, plan))
        > plan.available_height
}

fn panel_metrics_for_panel(
    panel: &TenFootDetailPanel,
    plan: &DetailLayoutPlan,
) -> DetailRailMetrics {
    let mut metrics = panel_metrics_for_id(&panel.id, plan);
    if panel_needs_compact_cards(panel, plan) {
        let width = (plan.content_width
            - 2.0 * panel_band_padding(plan)
            - 2.0 * panel_body_padding(plan))
        .max(1.0);
        let aspect = match metrics.variant {
            DetailRailCardVariant::StillWide => 16.0 / 9.0,
            _ => 2.0 / 3.0,
        };
        let art_height = metrics
            .art_height
            .min(plan.available_height * 0.42)
            .max(1.0);
        let art_width = (art_height * aspect).min(width);
        metrics = DetailRailMetrics {
            card_width: width,
            art_width,
            art_height: art_width / aspect,
            card_height: art_width / aspect + metrics.text_zone_height,
            stride: width + metrics.gap,
            visible_rows: 1,
            scroll_height: art_width / aspect + metrics.text_zone_height,
            ..metrics
        };
    }
    if matches!(panel.id, TenFootDetailPanelId::Credits(_, _)) {
        let columns = visible_panel_columns_for_metrics(
            plan.viewport_width,
            plan,
            metrics,
        );
        let chrome = panel_band_padding(plan) * 2.0
            + panel_header_height(plan)
            + panel_header_body_gap(plan)
            + panel_body_padding(plan) * 2.0;
        let rows_in_viewport = ((plan.available_height
            - 2.0 * scroll_follow_margin(plan)
            - chrome
            + metrics.gap)
            / (metrics.card_height + metrics.gap).max(1.0))
        .floor()
        .max(1.0) as usize;
        metrics.visible_rows = metrics
            .visible_rows
            .min(rows_in_viewport)
            .min(panel.items.len().div_ceil(columns.max(1)).max(1));
    }
    metrics
}

fn panel_height_for_panel(
    panel: &TenFootDetailPanel,
    plan: &DetailLayoutPlan,
    measured_heights: &HashMap<TenFootDetailPanelId, f32>,
) -> f32 {
    let minimum = if panel.single_season_actions() {
        panel_header_height(plan)
    } else {
        panel_height_for_metrics(plan, panel_metrics_for_panel(panel, plan))
    };
    minimum.max(*measured_heights.get(&panel.id).unwrap_or(&0.0))
}

fn panel_caption_revision(panel: &TenFootDetailPanel) -> u64 {
    let mut hasher = DefaultHasher::new();
    if let Some(playback) = &panel.season_playback {
        playback.season.hash(&mut hasher);
        for action in &playback.actions {
            action.action.hash(&mut hasher);
            action.label.hash(&mut hasher);
            action.subtitle.hash(&mut hasher);
        }
    }
    for item in &panel.items {
        item.id.hash(&mut hasher);
        item.rail_item.title.hash(&mut hasher);
        item.rail_item.meta.hash(&mut hasher);
        item.rail_item.badge.hash(&mut hasher);
        item.rail_item.progress.map(f32::to_bits).hash(&mut hasher);
    }
    hasher.finish()
}

#[derive(Debug, Clone)]
struct PanelBandMeasure {
    width: u32,
    viewport_height: u32,
    scale: u32,
    caption_revision: u64,
    height: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum TenFootDetailAction {
    Primary,
    StartOver,
    PlayOn,
    /// Retry watch state, beside Play from beginning (D12).
    Retry,
    Save,
    Series,
    Season,
    PlaySeason,
    MarkWatched,
    MarkUnwatched,
    Back,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TenFootDetailPanelId {
    SeriesSeasons(SeriesID),
    SeriesEpisodes(SeriesID),
    SeasonEpisodes(SeasonID),
    EpisodeSiblings(SeasonID),
    Credits(MediaID, CreditKind),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CreditKind {
    Cast,
    GuestCast,
    Crew,
}

impl TenFootDetailPanelId {
    fn title(&self) -> &'static str {
        match self {
            Self::SeriesSeasons(_) => "Select season",
            Self::SeriesEpisodes(_) => "Episodes",
            Self::SeasonEpisodes(_) => "Episodes",
            Self::EpisodeSiblings(_) => "This Season",
            Self::Credits(_, CreditKind::Cast) => "Cast",
            Self::Credits(_, CreditKind::GuestCast) => "Guest cast",
            Self::Credits(_, CreditKind::Crew) => "Crew",
        }
    }

    fn stable_key(&self) -> String {
        match self {
            Self::SeriesSeasons(series_id) => {
                format!("tenfoot:series:{}:seasons", series_id.to_uuid())
            }
            Self::SeriesEpisodes(series_id) => {
                format!("tenfoot:series:{}:episodes", series_id.to_uuid())
            }
            Self::SeasonEpisodes(season_id) => {
                format!("tenfoot:season:{}:episodes", season_id.to_uuid())
            }
            Self::EpisodeSiblings(season_id) => {
                format!("tenfoot:season:{}:siblings", season_id.to_uuid())
            }
            Self::Credits(media, kind) => format!("tenfoot:{media:?}:{kind:?}"),
        }
    }

    fn rail_kind(&self) -> DetailRailKind {
        match self {
            Self::SeriesSeasons(_) => DetailRailKind::Seasons,
            Self::SeriesEpisodes(_)
            | Self::SeasonEpisodes(_)
            | Self::EpisodeSiblings(_) => DetailRailKind::Episodes,
            Self::Credits(_, _) => DetailRailKind::Cast,
        }
    }

    fn card_variant(&self) -> DetailRailCardVariant {
        match self {
            Self::SeriesSeasons(_) => DetailRailCardVariant::Poster,
            Self::SeriesEpisodes(_)
            | Self::SeasonEpisodes(_)
            | Self::EpisodeSiblings(_) => DetailRailCardVariant::StillWide,
            Self::Credits(_, _) => DetailRailCardVariant::Profile,
        }
    }

    fn carousel_key(&self) -> CarouselKey {
        match self {
            Self::SeriesSeasons(series_id) => {
                CarouselKey::ShowSeasons(series_id.to_uuid())
            }
            Self::SeriesEpisodes(series_id) => {
                CarouselKey::DetailSeriesEpisodes(series_id.to_uuid())
            }
            Self::SeasonEpisodes(season_id) => {
                CarouselKey::SeasonEpisodes(season_id.to_uuid())
            }
            Self::EpisodeSiblings(season_id) => {
                CarouselKey::DetailEpisodeSiblings(season_id.to_uuid())
            }
            Self::Credits(_, CreditKind::Cast) => {
                CarouselKey::Custom("TenFootCast")
            }
            Self::Credits(_, CreditKind::GuestCast) => {
                CarouselKey::Custom("TenFootGuestCast")
            }
            Self::Credits(_, CreditKind::Crew) => {
                CarouselKey::Custom("TenFootCrew")
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TenFootDetailItemId {
    Season(SeasonID),
    Episode(EpisodeID),
    Credit(String),
}

impl TenFootDetailItemId {
    fn stable_id(&self) -> String {
        match self {
            Self::Season(id) => format!("season:{}", id.to_uuid()),
            Self::Episode(id) => format!("episode:{}", id.to_uuid()),
            Self::Credit(id) => id.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum TenFootDetailFocusId {
    Action(TenFootDetailAction),
    Title(usize),
    Description(usize),
    ChannelControls(MediaID),
    Metadata(usize),
    PanelHeading {
        panel: TenFootDetailPanelId,
        item: TenFootDetailItemId,
        part: PanelHeadingPart,
    },
    PanelItem {
        panel: TenFootDetailPanelId,
        item: TenFootDetailItemId,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PanelHeadingPart {
    Title,
    Range,
    Status,
    Playback(TenFootDetailAction),
    Watch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetailReadingKind {
    TitleContext,
    Description,
}
#[derive(Debug, Clone)]
struct DetailReadingMeasure {
    media: MediaID,
    width: u32,
    viewport_height: u32,
    scale: u32,
    revision: u64,
    height: f32,
}

#[derive(Debug, Clone)]
pub struct TenFootDetailState {
    pub focus_id: Option<TenFootDetailFocusId>,
    pub scrollable_id: iced::widget::Id,
    pub scroll_y: f32,
    pub viewport_height: f32,
    panel_windows: HashMap<TenFootDetailPanelId, usize>,
    panel_positions: HashMap<TenFootDetailPanelId, usize>,
    channel_opener: Option<TenFootDetailAction>,
    title_opener: Option<TenFootDetailAction>,
    description_opener: Option<TenFootDetailAction>,
    title_context_measure: Option<DetailReadingMeasure>,
    description_measure: Option<DetailReadingMeasure>,
    title_measure: Option<(MediaID, u32, u32, u32, u64, f32)>,
    hero_measure: Option<(MediaID, u32, u32, u32, f32)>,
    channel_measure: Option<(MediaID, u32, u32, f32)>,
    metadata_measure: Option<(MediaID, u32, u32, f32)>,
    panel_measures: HashMap<TenFootDetailPanelId, PanelBandMeasure>,
}

impl Default for TenFootDetailState {
    fn default() -> Self {
        Self {
            focus_id: None,
            scrollable_id: iced::widget::Id::unique(),
            scroll_y: 0.0,
            viewport_height: 0.0,
            panel_windows: HashMap::new(),
            panel_positions: HashMap::new(),
            channel_opener: None,
            title_opener: None,
            description_opener: None,
            title_context_measure: None,
            description_measure: None,
            title_measure: None,
            hero_measure: None,
            channel_measure: None,
            metadata_measure: None,
            panel_measures: HashMap::new(),
        }
    }
}

impl TenFootDetailState {
    pub fn new() -> Self {
        Self::default()
    }

    fn resolved_focus(
        &self,
        data: &TenFootDetailData,
    ) -> Option<TenFootDetailFocusId> {
        self.focus_id
            .as_ref()
            .filter(|focus| data.contains_focus(focus))
            .cloned()
            .or_else(|| {
                let TenFootDetailFocusId::Title(page) =
                    self.focus_id.as_ref()?
                else {
                    return None;
                };
                if data.title_pages() > 0 {
                    Some(TenFootDetailFocusId::Title(
                        (*page).min(data.title_pages() - 1),
                    ))
                } else {
                    self.title_opener
                        .map(TenFootDetailFocusId::Action)
                        .filter(|focus| data.contains_focus(focus))
                }
            })
            .or_else(|| {
                let TenFootDetailFocusId::Description(page) =
                    self.focus_id.as_ref()?
                else {
                    return None;
                };
                if data.has_description() {
                    Some(TenFootDetailFocusId::Description(
                        (*page).min(data.description_pages() - 1),
                    ))
                } else {
                    data.description_return_focus()
                }
            })
            .or_else(|| {
                let TenFootDetailFocusId::Metadata(page) =
                    self.focus_id.as_ref()?
                else {
                    return None;
                };
                (!data.sections.is_empty()).then_some(
                    TenFootDetailFocusId::Metadata(
                        (*page).min(data.metadata_pages().saturating_sub(1)),
                    ),
                )
            })
            .or_else(|| {
                let TenFootDetailFocusId::PanelHeading { panel, item, .. } =
                    self.focus_id.as_ref()?
                else {
                    return None;
                };
                let card = TenFootDetailFocusId::PanelItem {
                    panel: panel.clone(),
                    item: item.clone(),
                };
                data.contains_focus(&card).then_some(card)
            })
            .or_else(|| {
                let panel = match self.focus_id.as_ref()? {
                    TenFootDetailFocusId::PanelItem { panel, .. }
                    | TenFootDetailFocusId::PanelHeading { panel, .. } => panel,
                    _ => return None,
                };
                let current = data.panel(panel)?;
                let index = *self.panel_positions.get(panel).unwrap_or(&0);
                data.focus_for_panel_index(current, index)
            })
            .or_else(|| data.first_focus())
    }

    fn panel_window_start(
        &self,
        panel: &TenFootDetailPanelId,
        total: usize,
        columns: usize,
        rows: usize,
    ) -> usize {
        bounded_panel_window_start(
            *self.panel_windows.get(panel).unwrap_or(&0),
            None,
            total,
            columns,
            rows,
        )
    }

    fn follow_focus_window(
        &mut self,
        data: &TenFootDetailData,
        focus: &TenFootDetailFocusId,
        columns: usize,
        rows: usize,
    ) {
        let Some((panel, index, total)) = data.panel_item_position(focus)
        else {
            return;
        };

        let current = *self.panel_windows.get(&panel).unwrap_or(&0);
        let next = bounded_panel_window_start(
            current,
            Some(index),
            total,
            columns.max(1),
            rows.max(1),
        );
        self.panel_positions.insert(panel.clone(), index);
        self.panel_windows.insert(panel, next);
    }

    fn scroll_task_for_focus(
        &mut self,
        data: &TenFootDetailData,
        focus: &TenFootDetailFocusId,
        plan: &DetailLayoutPlan,
        fallback_height: f32,
    ) -> Task<UiMessage> {
        // Hero actions use their actual widget bounds. A later rail/metadata
        // measurement must not undo that reveal by following the whole hero.
        if matches!(
            focus,
            TenFootDetailFocusId::Action(_)
                | TenFootDetailFocusId::Title(_)
                | TenFootDetailFocusId::Description(_)
                | TenFootDetailFocusId::PanelHeading { .. }
                | TenFootDetailFocusId::PanelItem { .. }
        ) {
            return Task::none();
        }
        let Some((top, height)) = data.focus_vertical_bounds(focus, plan)
        else {
            return Task::none();
        };

        let viewport_height = if self.viewport_height > 0.0 {
            self.viewport_height.min(fallback_height)
        } else {
            fallback_height
        }
        .max(1.0);
        let visible_top = self.scroll_y;
        let visible_bottom = visible_top + viewport_height;
        let margin = scroll_follow_margin(plan);
        let target = if top < visible_top + margin {
            (top - margin).max(0.0)
        } else if top + height > visible_bottom - margin {
            (top + height + margin - viewport_height).max(0.0)
        } else {
            return Task::none();
        };

        if (target - self.scroll_y).abs() < 1.0 {
            return Task::none();
        }

        self.scroll_y = target;
        scroll_to::<UiMessage>(
            self.scrollable_id.clone(),
            iced::widget::scrollable::AbsoluteOffset { x: 0.0, y: target },
        )
    }
}

#[derive(Debug, Clone)]
pub enum TenFootDetailMessage {
    ReadingMeasured {
        kind: DetailReadingKind,
        media: MediaID,
        width: u32,
        viewport_height: u32,
        scale: u32,
        revision: u64,
        height: f32,
        witness: LayoutWitness,
    },
    TitleMeasured {
        media: MediaID,
        width: u32,
        viewport_height: u32,
        scale: u32,
        revision: u64,
        height: f32,
        witness: LayoutWitness,
    },
    LayoutReady {
        media: MediaID,
        focus: TenFootDetailFocusId,
        witness: LayoutWitness,
    },
    HeroMeasured {
        media: MediaID,
        width: u32,
        viewport_height: u32,
        scale: u32,
        height: f32,
        witness: LayoutWitness,
    },
    FocusRevealed {
        media: MediaID,
        focus: TenFootDetailFocusId,
        witness: LayoutWitness,
        measurement: crate::common::input_focus::RevealMeasurement,
    },
    Move(SpatialDirection),
    ActivateFocused,
    Activate(TenFootDetailFocusId),
    /// A pointer press retains the selected season and drawn revision.
    ActivateSeason(SeasonPlaybackTap),
    Focus(TenFootDetailFocusId),
    LeaveChannelControls {
        media: MediaID,
        direction: SpatialDirection,
    },
    ChannelCommand {
        media: MediaID,
        message: Box<DomainMessage>,
    },
    ChannelMeasured {
        media: MediaID,
        width: u32,
        scale: u32,
        height: f32,
    },
    Back,
    Scrolled(scrollable::Viewport),
    MetadataMeasured {
        media: MediaID,
        width: u32,
        scale: u32,
        height: f32,
    },
    PanelBandMeasured {
        media: MediaID,
        witness: LayoutWitness,
        panel: TenFootDetailPanelId,
        width: u32,
        viewport_height: u32,
        scale: u32,
        caption_revision: u64,
        height: f32,
    },
}

impl From<TenFootDetailMessage> for UiMessage {
    fn from(message: TenFootDetailMessage) -> Self {
        UiMessage::TenFootDetail(message)
    }
}

#[derive(Clone)]
struct DetailActionSpec {
    action: TenFootDetailAction,
    label: String,
    subtitle: String,
    activation: TenFootDetailActivation,
    /// The Rust action shown in this slot, stepped as Activate when the slot
    /// is activated (D17, I2); none for host-only slots (Save).
    source: Option<ferrex_presentation::detail_page::DetailActionKind>,
}

// The layout reducers' goldens hash this data's Debug form; the Rust source
// is a press concern, so it is left out of it.
impl std::fmt::Debug for DetailActionSpec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DetailActionSpec")
            .field("action", &self.action)
            .field("label", &self.label)
            .field("subtitle", &self.subtitle)
            .field("activation", &self.activation)
            .finish()
    }
}

#[derive(Debug, Clone)]
pub struct SeasonPlaybackTap {
    focus: TenFootDetailFocusId,
    gate: crate::domains::ui::views::detail::page::Gate,
}

#[derive(Debug, Clone)]
struct SeasonPlayback {
    season: SeasonID,
    actions: Vec<DetailActionSpec>,
    gate: crate::domains::ui::views::detail::page::Gate,
}

impl SeasonPlayback {
    fn focus(
        &self,
        panel: &TenFootDetailPanelId,
        action: TenFootDetailAction,
    ) -> TenFootDetailFocusId {
        TenFootDetailFocusId::PanelHeading {
            panel: panel.clone(),
            item: TenFootDetailItemId::Season(self.season),
            part: PanelHeadingPart::Playback(action),
        }
    }

    fn spec(
        &self,
        panel: &TenFootDetailPanelId,
        focus: &TenFootDetailFocusId,
    ) -> Option<&DetailActionSpec> {
        self.actions
            .iter()
            .find(|spec| self.focus(panel, spec.action) == *focus)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum TenFootDetailActivation {
    PlayMedia(MediaID),
    PlayOn(MediaID),
    /// Resume exactly where the label says, in milliseconds (D10).
    PlayMediaAt(MediaID, u64),
    PlayMediaFromStart(MediaID),
    /// Read the watch cache again (D12).
    RefreshWatch,
    PlaySeriesNextEpisode(SeriesID),
    ViewSeason(SeriesID, SeasonID),
    ViewSeries(SeriesID),
    ViewEpisode(EpisodeID),
    Save(MediaID),
    BulkWatch(MediaID, bool),
    ChooseBulkWatch(MediaID),
    Back,
    Inspect,
}

#[derive(Debug, Clone)]
enum DetailImage {
    Poster {
        media_uuid: Uuid,
        iid: Option<Uuid>,
        placeholder: lucide_icons::Icon,
    },
    Still {
        media_uuid: Uuid,
        iid: Option<Uuid>,
    },
    None,
}

#[derive(Debug, Clone)]
struct TenFootDetailPanel {
    season_playback: Option<SeasonPlayback>,
    id: TenFootDetailPanelId,
    empty_message: String,
    items: Vec<TenFootDetailPanelItem>,
}

impl TenFootDetailPanel {
    fn selected_season(&self) -> Option<SeasonID> {
        if !matches!(self.id, TenFootDetailPanelId::SeriesSeasons(_)) {
            return None;
        }
        self.season_playback
            .as_ref()
            .map(|playback| playback.season)
            .or_else(|| {
                self.items.iter().find_map(|item| match item.id {
                    TenFootDetailItemId::Season(id)
                        if item.rail_item.selected =>
                    {
                        Some(id)
                    }
                    _ => None,
                })
            })
    }
    fn season_watch_focus(&self) -> Option<TenFootDetailFocusId> {
        Some(TenFootDetailFocusId::PanelHeading {
            panel: self.id.clone(),
            item: TenFootDetailItemId::Season(self.selected_season()?),
            part: PanelHeadingPart::Watch,
        })
    }
    fn single_season_actions(&self) -> bool {
        matches!(self.id, TenFootDetailPanelId::SeriesSeasons(_))
            && self.items.len() == 1
    }

    fn playback_focus(&self, index: usize) -> Option<TenFootDetailFocusId> {
        let playback = self.season_playback.as_ref()?;
        let action = playback.actions.get(index)?;
        Some(playback.focus(&self.id, action.action))
    }

    #[cfg(test)]
    fn media_rail(&self) -> DetailMediaRail {
        DetailMediaRail {
            items: self
                .items
                .iter()
                .map(|item| item.media_rail_item(&self.id))
                .collect(),
            ..self.media_rail_header()
        }
    }

    /// The rail's identity, presentation and policy without its cards. The
    /// view converts only the visible window's items (`media_rail_item`), so a
    /// long rail no longer clones every card per frame; card identity is
    /// `stable_key:stable_id` either way.
    fn media_rail_header(&self) -> DetailMediaRail {
        DetailMediaRail {
            stable_key: self.id.stable_key(),
            kind: self.id.rail_kind(),
            card_variant: self.id.card_variant(),
            carousel_key: Some(self.id.carousel_key()),
            title: self.id.title().to_string(),
            items: Vec::new(),
            empty_message: Some(self.empty_message.clone()),
            activation_policy: if matches!(
                self.id,
                TenFootDetailPanelId::Credits(_, _)
            ) {
                DetailRailActivationPolicy::Disabled
            } else {
                DetailRailActivationPolicy::Navigate
            },
        }
    }
}

#[derive(Debug, Clone)]
struct TenFootDetailPanelItem {
    id: TenFootDetailItemId,
    activation: TenFootDetailActivation,
    rail_item: DetailMediaRailItem,
}

impl TenFootDetailPanelItem {
    fn id(&self) -> TenFootDetailItemId {
        self.id.clone()
    }

    fn activation(&self) -> TenFootDetailActivation {
        self.activation.clone()
    }

    fn media_rail_item(
        &self,
        panel: &TenFootDetailPanelId,
    ) -> DetailMediaRailItem {
        let mut item = self.rail_item.clone();
        let focus = TenFootDetailFocusId::PanelItem {
            panel: panel.clone(),
            item: self.id(),
        };
        item.on_press = Some(
            if matches!(self.activation, TenFootDetailActivation::Inspect) {
                TenFootDetailMessage::Focus(focus)
            } else {
                TenFootDetailMessage::Activate(focus)
            }
            .into(),
        );
        item
    }
}

#[derive(Debug, Clone)]
struct TenFootDetailData {
    eyebrow: String,
    title: String,
    subtitle: String,
    metadata: Vec<String>,
    overview: String,
    image: DetailImage,
    actions: Vec<DetailActionSpec>,
    panels: Vec<TenFootDetailPanel>,
    notice: Option<String>,
    sections: Vec<DetailSection>,
    channel_media: Option<MediaID>,
    channel_height: f32,
    metadata_height: f32,
    metadata_page_height: f32,
    title_height: f32,
    title_page_height: f32,
    title_action: Option<TenFootDetailAction>,
    title_context_overflows: bool,
    description_action: Option<TenFootDetailAction>,
    description_height: f32,
    description_page_height: f32,
    description_stride: f32,
    native_panel_heights: HashMap<TenFootDetailPanelId, f32>,
    heading_reading_panels: HashSet<TenFootDetailPanelId>,
}

/// A series' seasons and episodes in canonical play order.
///
/// The order matches `ferrex_player_media::selectors::ordered_series_episodes`
/// (repository seasons sorted by season number; each season's episodes sorted
/// by episode number and concatenated, skipping a season whose read fails;
/// then a stable sort by (season, episode)), so the next/first episode can be
/// chosen from `episodes` with `select_next_from_ordered_episodes`.
struct SeriesEpisodeWalk {
    seasons: Vec<ferrex_core::player_prelude::SeasonReference>,
    seasons_unavailable: bool,
    episodes: Vec<ferrex_core::player_prelude::EpisodeReference>,
    episode_fetch_failed: bool,
}

impl SeriesEpisodeWalk {
    fn read(state: &State, series_id: SeriesID) -> Self {
        let accessor = &state.domains.ui.state.repo_accessor;
        let seasons_result = accessor.get_series_seasons(&series_id);
        let seasons_unavailable = seasons_result.is_err();
        let mut seasons = seasons_result.unwrap_or_default();
        seasons.sort_by_key(|season| {
            ferrex_presentation::detail_page::season_order(u32::from(
                season.season_number.value(),
            ))
        });

        let mut episode_fetch_failed = false;
        let mut episodes = Vec::new();
        for season in &seasons {
            match accessor.get_season_episodes(&season.id) {
                Ok(mut season_episodes) => {
                    season_episodes
                        .sort_by_key(|episode| episode.episode_number.value());
                    episodes.extend(season_episodes);
                }
                Err(_) => {
                    episode_fetch_failed = true;
                }
            }
        }
        episodes.sort_by_key(|episode| {
            (
                episode.season_number.value(),
                episode.episode_number.value(),
            )
        });
        Self {
            seasons,
            seasons_unavailable,
            episodes,
            episode_fetch_failed,
        }
    }
}

/// Parent series title read from the archived record, without deserializing
/// the series' details, cast and crew just for its name.
fn parent_series_title(state: &State, series_id: SeriesID) -> Option<String> {
    state
        .domains
        .ui
        .state
        .repo_accessor
        .get_series_yoke(&MediaID::Series(series_id))
        .ok()
        .map(|series| series.get().title.to_string())
}

impl TenFootDetailData {
    fn title_pages(&self) -> usize {
        if self.title_height > 0.0
            && (self.title_height > self.title_page_height
                || self.title_context_overflows)
        {
            (self.title_height / self.title_page_height.max(1.0)).ceil()
                as usize
        } else {
            0
        }
    }
    fn title_return_focus(&self) -> Option<TenFootDetailFocusId> {
        self.title_action
            .map(TenFootDetailFocusId::Action)
            .filter(|focus| self.contains_focus(focus))
            .or_else(|| self.first_focus())
    }
    fn has_description(&self) -> bool {
        !self.subtitle.is_empty()
            || !self.metadata.is_empty()
            || !self.overview.is_empty()
            || self.notice.is_some()
    }
    fn description_pages(&self) -> usize {
        ((self.description_height - self.description_page_height).max(0.0)
            / self.description_stride.max(1.0))
        .ceil() as usize
            + 1
    }
    fn description_return_focus(&self) -> Option<TenFootDetailFocusId> {
        self.description_action
            .map(TenFootDetailFocusId::Action)
            .filter(|focus| self.contains_focus(focus))
            .or_else(|| self.first_focus())
    }
    fn description_last_focus(&self) -> Option<TenFootDetailFocusId> {
        self.has_description().then(|| {
            TenFootDetailFocusId::Description(self.description_pages() - 1)
        })
    }
    fn metadata_pages(&self) -> usize {
        (self.metadata_height / self.metadata_page_height.max(1.0))
            .ceil()
            .max(1.0) as usize
    }
    /// Repository-backed content plus measurements for `state`'s own plan.
    fn from_state(state: &State) -> Self {
        Self::from_state_with_plan(state, &tenfoot_detail_layout_plan(state))
    }

    /// `plan` must be `tenfoot_detail_layout_plan(state)` for this same state;
    /// callers that already solved it pass it in instead of solving twice.
    fn from_state_with_plan(state: &State, plan: &DetailLayoutPlan) -> Self {
        let mut data = Self::build_base(state);
        data.finish(state, plan);
        data
    }

    /// Repository reads and action specs: everything that depends on the
    /// route, repository and watch state but not on the layout plan or on any
    /// stored measurement. A reducer builds this once per message and re-runs
    /// only `finish` after it stores a measurement.
    fn build_base(state: &State) -> Self {
        #[cfg(test)]
        DETAIL_DATA_BUILDS.with(|count| count.set(count.get() + 1));
        let mut data = match state.domains.ui.state.view.clone() {
            crate::domains::ui::types::ViewState::MovieDetail {
                movie_id,
                ..
            } => Self::movie(state, movie_id),
            crate::domains::ui::types::ViewState::SeriesDetail {
                series_id,
                ..
            } => Self::series(state, series_id),
            crate::domains::ui::types::ViewState::SeasonDetail {
                series_id,
                season_id,
                ..
            } => Self::season(state, series_id, season_id),
            crate::domains::ui::types::ViewState::EpisodeDetail {
                episode_id,
                ..
            } => Self::episode(state, episode_id),
            _ => Self::unavailable("Details unavailable"),
        };
        let save_target = match state.domains.ui.state.view {
            crate::domains::ui::types::ViewState::MovieDetail {
                movie_id,
                ..
            } => Some(MediaID::Movie(movie_id)),
            crate::domains::ui::types::ViewState::SeriesDetail {
                series_id,
                ..
            } => Some(MediaID::Series(series_id)),
            _ => None,
        };
        if let Some(media) =
            save_target.filter(|_| !matches!(data.image, DetailImage::None))
        {
            let index = data
                .actions
                .iter()
                .position(|action| action.action == TenFootDetailAction::Back)
                .unwrap_or(data.actions.len());
            data.actions.insert(
                index,
                DetailActionSpec {
                    action: TenFootDetailAction::Save,
                    label: "Save".into(),
                    subtitle: String::new(),
                    activation: TenFootDetailActivation::Save(media),
                    source: None,
                },
            );
        }
        if let crate::domains::ui::types::ViewState::EpisodeDetail {
            episode_id,
        } = state.domains.ui.state.view
        {
            if let Ok(Media::Episode(episode)) = state
                .domains
                .ui
                .state
                .repo_accessor
                .get(&MediaID::Episode(episode_id))
            {
                let parents = ferrex_presentation::detail_page::DetailParents {
                    series: ferrex_presentation::play_intent::MediaKey(
                        episode.series_id.to_uuid(),
                    ),
                    series_title: parent_series_title(state, episode.series_id)
                        .unwrap_or_else(|| "Series".into()),
                    season: ferrex_presentation::play_intent::MediaKey(
                        episode.season_id.to_uuid(),
                    ),
                    season_number: u32::from(episode.season_number.value()),
                    episode: Some(ferrex_presentation::play_intent::MediaKey(
                        episode.id.to_uuid(),
                    )),
                };
                for (index, action) in
                    ferrex_presentation::detail_page::parent_actions(&parents)
                        .into_iter()
                        .enumerate()
                {
                    data.actions.push(DetailActionSpec {
                        action: if index == 0 {
                            TenFootDetailAction::Series
                        } else {
                            TenFootDetailAction::Season
                        },
                        label: action.label.en,
                        subtitle: String::new(),
                        activation: if index == 0 {
                            TenFootDetailActivation::ViewSeries(
                                episode.series_id,
                            )
                        } else {
                            TenFootDetailActivation::ViewSeason(
                                episode.series_id,
                                episode.season_id,
                            )
                        },
                        source: None,
                    });
                }
            }
        }
        if let crate::domains::ui::types::ViewState::SeasonDetail {
            series_id,
            season_id,
        } = state.domains.ui.state.view
            && let Ok(Media::Season(season)) = state
                .domains
                .ui
                .state
                .repo_accessor
                .get(&MediaID::Season(season_id))
        {
            let parents = ferrex_presentation::detail_page::DetailParents {
                series: ferrex_presentation::play_intent::MediaKey(
                    series_id.to_uuid(),
                ),
                series_title: parent_series_title(state, series_id)
                    .unwrap_or_else(|| "Series".into()),
                season: ferrex_presentation::play_intent::MediaKey(
                    season_id.to_uuid(),
                ),
                season_number: u32::from(season.season_number.value()),
                episode: None,
            };
            if let Some(action) =
                ferrex_presentation::detail_page::parent_actions(&parents)
                    .into_iter()
                    .next()
            {
                data.actions.push(DetailActionSpec {
                    action: TenFootDetailAction::Series,
                    label: action.label.en,
                    subtitle: String::new(),
                    activation: TenFootDetailActivation::ViewSeries(series_id),
                    source: None,
                });
            }
        }
        for action in &mut data.actions {
            if action.action == TenFootDetailAction::Back {
                action.label =
                    crate::domains::ui::shell_ui::navigation::back_label(state);
            }
            let media = match action.activation {
                TenFootDetailActivation::PlayMedia(id)
                | TenFootDetailActivation::PlayMediaFromStart(id)
                | TenFootDetailActivation::PlayMediaAt(id, _) => Some(id),
                _ => None,
            };
            if action.action == TenFootDetailAction::Primary
                && action.source != Some(ferrex_presentation::detail_page::DetailActionKind::PlayFromBeginning)
                && let Some(MediaID::Episode(id)) = media
                && let Ok(Media::Episode(episode)) = state
                    .domains
                    .ui
                    .state
                    .repo_accessor
                    .get(&MediaID::Episode(id))
            {
                let position = match action.activation {
                    TenFootDetailActivation::PlayMediaAt(_, ms) => Some(ms),
                    _ => None,
                };
                action.label =
                    ferrex_presentation::detail_page::episode_play_label(
                        action.label.starts_with("Resume"),
                        u32::from(episode.season_number.value()),
                        u32::from(episode.episode_number.value()),
                        position,
                    );
            }
        }
        data
    }

    /// Apply the plan and the stored measurements to a `build_base` result.
    /// Every field written here is assigned from `state`/`plan` alone (native
    /// panel heights are cleared first), so calling it again after a reducer
    /// stores a measurement yields exactly what a fresh `from_state` would.
    fn finish(&mut self, state: &State, plan: &DetailLayoutPlan) {
        let data = self;
        data.heading_reading_panels = data
            .panels
            .iter()
            .filter(|panel| {
                !panel.single_season_actions()
                    && panel_needs_heading_reading(panel, plan)
            })
            .map(|panel| panel.id.clone())
            .collect();
        data.title_action = state.domains.ui.state.tenfoot_detail.title_opener;
        data.title_page_height = title_page_height(plan);
        data.title_height = state
            .domains
            .ui
            .state
            .tenfoot_detail
            .title_measure
            .filter(|(media, width, height, scale, revision, _)| {
                Some(*media) == detail_media(state)
                    && *width == plan.content_width.to_bits()
                    && *height == plan.viewport_height.to_bits()
                    && *scale == plan.scale.to_bits()
                    && *revision == title_revision(&data.title)
            })
            .map_or(0.0, |(_, _, _, _, _, height)| height);
        data.description_action =
            state.domains.ui.state.tenfoot_detail.description_opener;
        data.title_context_overflows = reading_height(
            state,
            plan,
            DetailReadingKind::TitleContext,
            reading_revision(state, data, DetailReadingKind::TitleContext),
        )
        .is_some_and(|height| height > plan.available_height);
        data.description_height = reading_height(
            state,
            plan,
            DetailReadingKind::Description,
            reading_revision(state, data, DetailReadingKind::Description),
        )
        .unwrap_or(0.0);
        data.description_page_height =
            (plan.available_height - 8.0 * plan.scale).max(1.0);
        let overlap = [
            DetailTextRole::HeroSubtitle,
            DetailTextRole::Metadata,
            DetailTextRole::HeroOverview,
            DetailTextRole::NoticeBody,
        ]
        .into_iter()
        .map(|role| plan.typography.role(role).line_height_px())
        .fold(1.0_f32, f32::max);
        data.description_stride =
            (data.description_page_height - overlap).max(1.0);
        data.channel_media = channel_controls_target(state);
        data.channel_height = state
            .domains
            .ui
            .state
            .tenfoot_detail
            .channel_measure
            .filter(|(media, width, scale, _)| {
                Some(*media) == detail_media(state)
                    && !matches!(data.image, DetailImage::None)
                    && *width == plan.content_width.to_bits()
                    && *scale == plan.scale.to_bits()
            })
            .map_or(0.0, |(_, _, _, height)| height);
        data.native_panel_heights.clear();
        for panel in &data.panels {
            if let Some(measured) = state
                .domains
                .ui
                .state
                .tenfoot_detail
                .panel_measures
                .get(&panel.id)
                .filter(|measured| {
                    measured.width == plan.content_width.to_bits()
                        && measured.viewport_height
                            == plan.viewport_height.to_bits()
                        && measured.scale == plan.scale.to_bits()
                        && measured.caption_revision
                            == panel_caption_revision(panel)
                })
            {
                data.native_panel_heights
                    .insert(panel.id.clone(), measured.height);
            }
        }
        data.metadata_page_height =
            (plan.available_height - 2.0 * scroll_follow_margin(plan)).max(1.0);
        if !data.sections.is_empty() {
            data.metadata_height = state
                .domains
                .ui
                .state
                .tenfoot_detail
                .metadata_measure
                .filter(|(media, width, scale, _)| {
                    Some(*media) == detail_media(state)
                        && *width == plan.content_width.to_bits()
                        && *scale == plan.scale.to_bits()
                })
                .map(|(_, _, _, height)| height)
                .unwrap_or(
                    plan.section_grid.panel_min_height
                        * data.sections.len() as f32,
                );
        }
    }

    fn movie(state: &State, movie_id: MovieID) -> Self {
        let media_id = MediaID::Movie(movie_id);
        let Ok(Media::Movie(movie)) =
            state.domains.ui.state.repo_accessor.get(&media_id)
        else {
            return Self::unavailable("Movie unavailable");
        };

        let watch = watch_info_for_media(state, &media_id);
        let mut metadata = Vec::new();
        if let Some(year) = movie.release_year() {
            metadata.push(year.to_string());
        }
        if let Some(runtime) = movie.details.runtime {
            metadata.push(runtime_label(runtime));
        } else if let Some(duration) = movie
            .file
            .media_file_metadata
            .as_ref()
            .and_then(|meta| meta.duration)
        {
            metadata.push(duration_label(duration));
        }
        if let Some(rating) = movie.details.vote_average {
            metadata.push(format!("★ {:.1}", rating));
        }
        if let Some(content_rating) = movie.details.content_rating.as_ref() {
            metadata.push(content_rating.clone());
        }
        if let Some(progress) = watch.progress_label() {
            metadata.push(progress);
        }

        let genres = movie
            .details
            .genres
            .iter()
            .map(|genre| genre.name.as_str())
            .collect::<Vec<_>>()
            .join(", ");

        let subtitle = if genres.is_empty() {
            "Movie".to_string()
        } else {
            format!("Movie • {genres}")
        };

        Self {
            eyebrow: "Movie Details".to_string(),
            title: movie.title().to_string(),
            subtitle,
            metadata,
            overview: movie.details.overview.clone().unwrap_or_else(|| {
                "No overview is available for this movie.".to_string()
            }),
            image: DetailImage::Poster {
                media_uuid: movie_id.to_uuid(),
                iid: movie.details.primary_poster_iid,
                placeholder: lucide_icons::Icon::Film,
            },
            actions: tenfoot_actions(
                state,
                ferrex_presentation::detail_page::DetailKind::Movie,
                ferrex_presentation::detail_page::PlaybackFacts::Item {
                    progress: crate::domains::ui::views::detail::page::progress(
                        state, media_id,
                    ),
                    playable: true,
                },
                crate::domains::ui::views::detail::page::Targets {
                    item: Some(media_id),
                    ..Default::default()
                },
            ),
            panels: credit_panels(
                media_id,
                &movie.details.cast,
                &movie.details.crew,
                &[],
            ),
            notice: None,
            sections: movie_sections(&movie),
            channel_media: None,
            channel_height: 0.0,
            metadata_height: 0.0,
            metadata_page_height: 1.0,
            title_height: 0.0,
            title_page_height: 1.0,
            title_action: None,
            title_context_overflows: false,
            description_action: None,
            description_height: 0.0,
            description_page_height: 1.0,
            description_stride: 1.0,
            native_panel_heights: HashMap::new(),
            heading_reading_panels: HashSet::new(),
        }
    }

    fn series(state: &State, series_id: SeriesID) -> Self {
        let media_id = MediaID::Series(series_id);
        let Ok(Media::Series(series)) =
            state.domains.ui.state.repo_accessor.get(&media_id)
        else {
            return Self::unavailable("Series unavailable");
        };

        let SeriesEpisodeWalk {
            seasons,
            seasons_unavailable,
            episodes,
            episode_fetch_failed,
        } = SeriesEpisodeWalk::read(state, series_id);

        // `episodes` is already in the selectors' canonical series order (see
        // `SeriesEpisodeWalk`), so choose from it instead of walking and
        // deserializing every season and episode again.
        let next_episode =
            selectors::select_next_episode_from_ordered(state, &episodes);
        let first_episode = episodes
            .iter()
            .find(|episode| episode.season_number.value() != 0)
            .map(|episode| episode.id);
        let selected_season =
            crate::domains::ui::shell_ui::navigation::selected_season(
                state, series_id,
            );
        let selected_episode =
            ferrex_presentation::navigation::series_selection(
                &state.domains.ui.state.navigation.view().top,
            )
            .and_then(|selection| selection.episode)
            .or(next_episode.map(|id| {
                ferrex_presentation::play_intent::MediaKey(id.to_uuid())
            }));

        let mut metadata = Vec::new();
        if let Some(first_air_date) = series.details.first_air_date.as_ref() {
            if let Some(year) = first_air_date.split('-').next() {
                metadata.push(year.to_string());
            }
        }
        if !seasons.is_empty() {
            metadata.push(plural_label(seasons.len(), "season", "seasons"));
        } else if let Some(count) = series.details.number_of_seasons {
            metadata.push(plural_label(count as usize, "season", "seasons"));
        }
        if !episodes.is_empty() {
            metadata.push(plural_label(episodes.len(), "episode", "episodes"));
        } else if let Some(count) = series.details.number_of_episodes {
            metadata.push(plural_label(count as usize, "episode", "episodes"));
        }
        if let Some(rating) = series.details.vote_average {
            metadata.push(format!("★ {:.1}", rating));
        }
        if let Some(status) = series.details.status.as_ref() {
            metadata.push(status.clone());
        }

        let genres = series
            .details
            .genres
            .iter()
            .map(|genre| genre.name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        let subtitle = if genres.is_empty() {
            "Series".to_string()
        } else {
            format!("Series • {genres}")
        };

        let mut panels = Vec::new();
        if !seasons.is_empty() {
            panels.push(TenFootDetailPanel {
            season_playback: None,
            id: TenFootDetailPanelId::SeriesSeasons(series_id),
            empty_message: if seasons_unavailable {
                "Seasons are unavailable right now.".into()
            } else {
                "No seasons to show.".into()
            },
            items: seasons
                .iter()
                .map(|season| {
                    season_panel_item(
                        season,
                        ImageSize::Poster(
                            state
                                .domains
                                .settings
                                .display
                                .library_poster_quality,
                        ),
                    )
                })
                .map(|mut item| {
                    if let TenFootDetailItemId::Season(id) = item.id {
                        item.rail_item.selected = Some(id) == selected_season;
                        if item.rail_item.selected { item.rail_item.title = format!("Selected · {}", item.rail_item.title); }
                        let season_episodes = episodes.iter().filter(|episode| episode.season_id == id).collect::<Vec<_>>();
                        let watched = season_episodes.iter().filter(|episode| {
                            crate::domains::ui::views::detail::page::verified_watch_item(state, MediaID::Episode(episode.id)).map(|item| item.watched)
                                .unwrap_or_else(|| matches!(crate::domains::ui::views::detail::page::progress(state, MediaID::Episode(episode.id)), ferrex_presentation::play_intent::ProgressFact::Recorded { row } if ferrex_presentation::play_intent::counts_as_watched(&row, &ferrex_presentation::play_intent::ResumePolicy::SERVER_DEFAULT)))
                        }).count() as u32;
                        let in_progress = season_episodes.iter().filter(|episode| matches!(ferrex_presentation::play_intent::start_choice(&crate::domains::ui::views::detail::page::progress(state, MediaID::Episode(episode.id)), &ferrex_presentation::play_intent::ResumePolicy::SERVER_DEFAULT), ferrex_presentation::play_intent::StartChoice::Resume { .. })).count() as u32;
                        item.rail_item.badge = ferrex_presentation::watch_actions::watch_badge(watched, season_episodes.len() as u32, in_progress);
                    }
                    item
                }).collect(),
        });
        }

        panels.push(TenFootDetailPanel {
            season_playback: None,
            id: TenFootDetailPanelId::SeriesEpisodes(series_id),
            empty_message: if episode_fetch_failed {
                "Some episodes are unavailable right now.".into()
            } else {
                "No episodes to show.".into()
            },
            items: episodes
                .iter()
                .filter(|episode| Some(episode.season_id) == selected_season)
                .map(|episode| {
                    let mut item =
                        episode_panel_item_with_watch(state, episode);
                    item.rail_item.selected = selected_episode
                        == Some(ferrex_presentation::play_intent::MediaKey(
                            episode.id.to_uuid(),
                        ));
                    item
                })
                .collect(),
        });

        panels.extend(credit_panels(
            media_id,
            &series.details.cast,
            &series.details.crew,
            &[],
        ));
        let mut actions = tenfoot_actions(
            state,
            ferrex_presentation::detail_page::DetailKind::Series,
            episode_playback(state, next_episode, first_episode, false),
            crate::domains::ui::views::detail::page::Targets {
                next: next_episode.map(MediaID::Episode),
                first: first_episode.map(MediaID::Episode),
                series: Some(series_id),
                watch: Some(MediaID::Series(series_id)),
                ..Default::default()
            },
        );

        if let Some(episode) = next_episode
            .and_then(|id| episodes.iter().find(|episode| episode.id == id))
            && let Some(primary) = actions
                .iter_mut()
                .find(|action| action.action == TenFootDetailAction::Primary)
        {
            let fact = crate::domains::ui::views::detail::page::progress(
                state,
                MediaID::Episode(episode.id),
            );
            let position = match ferrex_presentation::play_intent::start_choice(
                &fact,
                &ferrex_presentation::play_intent::ResumePolicy::SERVER_DEFAULT,
            ) {
                ferrex_presentation::play_intent::StartChoice::Resume {
                    position_ms,
                } => Some(position_ms),
                _ => None,
            };
            primary.label =
                ferrex_presentation::detail_page::episode_play_label(
                    primary.label.starts_with("Resume"),
                    u32::from(episode.season_number.value()),
                    u32::from(episode.episode_number.value()),
                    position,
                );
        }

        if let Some(season) = selected_season
            && let Some(panel) = panels.iter_mut().find(|panel| {
                matches!(panel.id, TenFootDetailPanelId::SeriesSeasons(_))
            })
        {
            let first =
                episodes.iter().find(|episode| episode.season_id == season);
            let next = selectors::select_next_episode_for_season(state, season)
                .and_then(|id| episodes.iter().find(|episode| episode.id == id))
                // Explicit Specials remains playable; ordinary series selection excludes it.
                .or(first);
            let (mut season_actions, note, gate) = tenfoot_shelf_at(
                state,
                crate::domains::ui::views::detail::page::DetailSite::TenFootSeason,
                ferrex_presentation::detail_page::DetailKind::Season,
                episode_playback(state, next.map(|e| e.id), first.map(|e| e.id), true),
                crate::domains::ui::views::detail::page::Targets {
                    next: next.map(|e| MediaID::Episode(e.id)),
                    first: first.map(|e| MediaID::Episode(e.id)),
                    ..Default::default()
                },
            );
            season_actions
                .retain(|spec| spec.action != TenFootDetailAction::Back);
            for spec in &mut season_actions {
                if spec.action == TenFootDetailAction::Primary {
                    spec.action = TenFootDetailAction::PlaySeason;
                    if let Some(episode) = next {
                        let position = match &spec.activation {
                            TenFootDetailActivation::PlayMediaAt(_, ms) => {
                                Some(*ms)
                            }
                            _ => None,
                        };
                        // Keep D12's explicit beginning-only label while progress is unavailable.
                        if spec.source != Some(ferrex_presentation::detail_page::DetailActionKind::PlayFromBeginning)
                            && spec.activation != TenFootDetailActivation::Inspect {
                            spec.label = ferrex_presentation::detail_page::episode_play_label(
                                spec.source == Some(ferrex_presentation::detail_page::DetailActionKind::Resume),
                                u32::from(episode.season_number.value()),
                                u32::from(episode.episode_number.value()), position);
                        }
                    }
                    if spec.subtitle.is_empty()
                        && let Some(note) = &note
                    {
                        spec.subtitle = note.clone();
                    }
                }
            }
            panel.season_playback = Some(SeasonPlayback {
                season,
                actions: season_actions,
                gate,
            });
        }

        let notice = if next_episode.is_none() {
            Some("No playable episodes are available.".into())
        } else {
            None
        };

        Self {
            eyebrow: "Series Details".to_string(),
            title: series.title().to_string(),
            subtitle,
            metadata,
            overview: series.details.overview.clone().unwrap_or_else(|| {
                "No overview is available for this series.".to_string()
            }),
            image: DetailImage::Poster {
                media_uuid: series_id.to_uuid(),
                iid: series.details.primary_poster_iid,
                placeholder: lucide_icons::Icon::Tv,
            },
            actions,
            panels,
            notice,
            sections: series_sections(&series.details),
            channel_media: None,
            channel_height: 0.0,
            metadata_height: 0.0,
            metadata_page_height: 1.0,
            title_height: 0.0,
            title_page_height: 1.0,
            title_action: None,
            title_context_overflows: false,
            description_action: None,
            description_height: 0.0,
            description_page_height: 1.0,
            description_stride: 1.0,
            native_panel_heights: HashMap::new(),
            heading_reading_panels: HashSet::new(),
        }
    }

    fn season(state: &State, series_id: SeriesID, season_id: SeasonID) -> Self {
        let media_id = MediaID::Season(season_id);
        let Ok(Media::Season(season)) =
            state.domains.ui.state.repo_accessor.get(&media_id)
        else {
            return Self::unavailable("Season unavailable");
        };

        let episodes_result = state
            .domains
            .ui
            .state
            .repo_accessor
            .get_season_episodes(&season_id);
        let episodes_unavailable = episodes_result.is_err();
        let mut episodes = episodes_result.unwrap_or_default();
        episodes.sort_by_key(|episode| episode.episode_number.value());

        // Same read and episode-number sort as the season selectors (a failed
        // read is empty in both), so choose from this list directly.
        let next_episode =
            selectors::select_next_episode_from_ordered(state, &episodes);
        let first_episode = episodes.first().map(|episode| episode.id);

        let series_title = parent_series_title(state, series_id);

        let mut metadata = Vec::new();
        metadata.push(season_title(&season));
        if !episodes.is_empty() {
            metadata.push(plural_label(episodes.len(), "episode", "episodes"));
        } else {
            metadata.push(plural_label(
                season.details.episode_count as usize,
                "episode",
                "episodes",
            ));
        }
        if let Some(air_date) = season.details.air_date.as_ref() {
            if let Some(year) = air_date.split('-').next() {
                metadata.push(year.to_string());
            }
        }
        if let Some(runtime) = season.details.runtime {
            metadata.push(format!("{} min avg", runtime));
        }

        let (actions, progress_note) = tenfoot_shelf(
            state,
            ferrex_presentation::detail_page::DetailKind::Season,
            episode_playback(state, next_episode, first_episode, true),
            crate::domains::ui::views::detail::page::Targets {
                next: next_episode.map(MediaID::Episode),
                first: first_episode.map(MediaID::Episode),
                watch: Some(MediaID::Season(season_id)),
                ..Default::default()
            },
        );

        // D12: with progress unavailable, Rust's note sits beside Play from
        // beginning.
        let notice = if next_episode.is_none() {
            Some("No playable episodes are available.".into())
        } else {
            progress_note
        };

        Self {
            eyebrow: "Season Details".to_string(),
            title: season
                .details
                .name
                .clone()
                .is_empty()
                .then(|| season_title(&season))
                .unwrap_or_else(|| season.details.name.clone()),
            subtitle: series_title
                .unwrap_or_else(|| "Series details unavailable".into()),
            metadata,
            overview: season.details.overview.clone().unwrap_or_else(|| {
                "No overview is available for this season.".to_string()
            }),
            image: DetailImage::Poster {
                media_uuid: season_id.to_uuid(),
                iid: season.details.primary_poster_iid,
                placeholder: lucide_icons::Icon::Tv,
            },
            actions,
            panels: vec![TenFootDetailPanel {
                season_playback: None,
                id: TenFootDetailPanelId::SeasonEpisodes(season_id),
                empty_message: if episodes_unavailable {
                    "Episodes are unavailable right now.".into()
                } else {
                    "No episodes to show.".into()
                },
                items: episodes.iter().map(episode_panel_item).collect(),
            }],
            notice,
            sections: facts_section(vec![optional_fact(
                "Air date",
                season.details.air_date.as_deref(),
            )]),
            channel_media: None,
            channel_height: 0.0,
            metadata_height: 0.0,
            metadata_page_height: 1.0,
            title_height: 0.0,
            title_page_height: 1.0,
            title_action: None,
            title_context_overflows: false,
            description_action: None,
            description_height: 0.0,
            description_page_height: 1.0,
            description_stride: 1.0,
            native_panel_heights: HashMap::new(),
            heading_reading_panels: HashSet::new(),
        }
    }

    fn episode(state: &State, episode_id: EpisodeID) -> Self {
        let media_id = MediaID::Episode(episode_id);
        let Ok(Media::Episode(episode)) =
            state.domains.ui.state.repo_accessor.get(&media_id)
        else {
            return Self::unavailable("Episode unavailable");
        };

        let watch = watch_info_for_media(state, &media_id);
        let siblings_result = state
            .domains
            .ui
            .state
            .repo_accessor
            .get_season_episodes(&episode.season_id);
        let siblings_unavailable = siblings_result.is_err();
        let mut siblings = siblings_result.unwrap_or_default();
        siblings.sort_by_key(|candidate| candidate.episode_number.value());

        let series_title = parent_series_title(state, episode.series_id);
        // Only the season number is needed, so read it from the archived
        // record instead of deserializing the whole season.
        let season_title = state
            .domains
            .ui
            .state
            .repo_accessor
            .get_season_yoke(&MediaID::Season(episode.season_id))
            .ok()
            .and_then(|season| {
                rkyv::deserialize::<
                    ferrex_model::numbers::SeasonNumber,
                    rkyv::rancor::Error,
                >(&season.get().season_number)
                .ok()
            })
            .map(|number| season_number_title(number.value()));

        let mut metadata = Vec::new();
        metadata.push(format!(
            "S{:02}E{:02}",
            episode.season_number.value(),
            episode.episode_number.value()
        ));
        if let Some(air_date) = episode.details.air_date.as_ref() {
            metadata.push(air_date.clone());
        }
        if let Some(runtime) = episode.details.runtime {
            metadata.push(format!("{} min", runtime));
        }
        if let Some(rating) = episode.details.vote_average {
            metadata.push(format!("★ {:.1}", rating));
        }
        if let Some(progress) = watch.progress_label() {
            metadata.push(progress);
        }

        let subtitle = [series_title, season_title]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>()
            .join(" • ");

        let panel_empty = if siblings_unavailable {
            "Episodes are unavailable right now.".into()
        } else {
            "No other episodes to show.".into()
        };

        Self {
            eyebrow: "Episode Details".to_string(),
            title: if episode.details.name.is_empty() {
                format!("Episode {}", episode.episode_number.value())
            } else {
                episode.details.name.clone()
            },
            subtitle: if subtitle.is_empty() {
                "Series and season details unavailable".into()
            } else {
                subtitle
            },
            metadata,
            overview: episode.details.overview.clone().unwrap_or_else(|| {
                "No overview is available for this episode.".to_string()
            }),
            image: DetailImage::Still {
                media_uuid: episode_id.to_uuid(),
                iid: episode.details.primary_still_iid,
            },
            actions: tenfoot_actions(
                state,
                ferrex_presentation::detail_page::DetailKind::Episode,
                ferrex_presentation::detail_page::PlaybackFacts::Item {
                    progress: crate::domains::ui::views::detail::page::progress(
                        state, media_id,
                    ),
                    playable: true,
                },
                crate::domains::ui::views::detail::page::Targets {
                    item: Some(media_id),
                    ..Default::default()
                },
            ),
            panels: std::iter::once(TenFootDetailPanel {
                season_playback: None,
                id: TenFootDetailPanelId::EpisodeSiblings(episode.season_id),
                empty_message: panel_empty,
                items: siblings
                    .iter()
                    .map(|sibling| {
                        let mut item =
                            episode_panel_item_with_watch(state, sibling);
                        item.rail_item.selected = sibling.id == episode_id;
                        item
                    })
                    .collect(),
            })
            .chain(credit_panels(
                media_id,
                &episode.details.cast,
                &episode.details.crew,
                &episode.details.guest_stars,
            ))
            .collect(),
            notice: None,
            sections: episode_sections(&episode),
            channel_media: None,
            channel_height: 0.0,
            metadata_height: 0.0,
            metadata_page_height: 1.0,
            title_height: 0.0,
            title_page_height: 1.0,
            title_action: None,
            title_context_overflows: false,
            description_action: None,
            description_height: 0.0,
            description_page_height: 1.0,
            description_stride: 1.0,
            native_panel_heights: HashMap::new(),
            heading_reading_panels: HashSet::new(),
        }
    }

    fn unavailable(title: impl Into<String>) -> Self {
        Self {
            eyebrow: "Details".to_string(),
            title: title.into(),
            subtitle: String::new(),
            metadata: Vec::new(),
            overview: String::new(),
            image: DetailImage::None,
            actions: action_specs(None, "Play", "", None),
            panels: Vec::new(),
            notice: None,
            sections: Vec::new(),
            channel_media: None,
            channel_height: 0.0,
            metadata_height: 0.0,
            metadata_page_height: 1.0,
            title_height: 0.0,
            title_page_height: 1.0,
            title_action: None,
            title_context_overflows: false,
            description_action: None,
            description_height: 0.0,
            description_page_height: 1.0,
            description_stride: 1.0,
            native_panel_heights: HashMap::new(),
            heading_reading_panels: HashSet::new(),
        }
    }

    fn first_focus(&self) -> Option<TenFootDetailFocusId> {
        self.actions
            .first()
            .map(|action| TenFootDetailFocusId::Action(action.action))
            .or_else(|| self.first_panel_focus_from(0, 0))
    }

    fn contains_focus(&self, focus: &TenFootDetailFocusId) -> bool {
        match focus {
            TenFootDetailFocusId::Title(page) => *page < self.title_pages(),
            TenFootDetailFocusId::Description(page) => {
                self.has_description() && *page < self.description_pages()
            }
            TenFootDetailFocusId::ChannelControls(media) => {
                self.channel_media == Some(*media)
            }
            TenFootDetailFocusId::Metadata(page) => {
                !self.sections.is_empty() && *page < self.metadata_pages()
            }
            TenFootDetailFocusId::Action(action) => {
                self.actions.iter().any(|spec| spec.action == *action)
            }
            TenFootDetailFocusId::PanelItem { panel, item } => {
                self.panel(panel).is_some_and(|panel| {
                    !panel.single_season_actions()
                        && panel.items.iter().any(|i| i.id() == *item)
                })
            }
            TenFootDetailFocusId::PanelHeading { panel, item, part } => {
                if *part == PanelHeadingPart::Watch {
                    self.panel(panel)
                        .and_then(|p| p.season_watch_focus())
                        .as_ref()
                        == Some(focus)
                } else if matches!(part, PanelHeadingPart::Playback(_)) {
                    self.season_playback_for_focus(focus).is_some()
                } else {
                    self.heading_reading_panels.contains(panel)
                        && self.panel(panel).is_some_and(|panel| {
                            panel.items.iter().any(|i| i.id() == *item)
                        })
                }
            }
        }
    }

    fn panel(
        &self,
        panel: &TenFootDetailPanelId,
    ) -> Option<&TenFootDetailPanel> {
        self.panels.iter().find(|candidate| &candidate.id == panel)
    }

    fn panel_index(&self, panel: &TenFootDetailPanelId) -> Option<usize> {
        self.panels
            .iter()
            .position(|candidate| &candidate.id == panel)
    }

    fn first_panel_focus_from(
        &self,
        start: usize,
        preferred_index: usize,
    ) -> Option<TenFootDetailFocusId> {
        self.panels.iter().skip(start).find_map(|panel| {
            if panel.items.is_empty() {
                return None;
            }
            self.entry_focus_for_panel_index(panel, preferred_index)
        })
    }

    fn previous_populated_panel(
        &self,
        before: usize,
    ) -> Option<&TenFootDetailPanel> {
        self.panels
            .iter()
            .take(before)
            .rev()
            .find(|panel| !panel.items.is_empty())
    }

    fn next_populated_panel(
        &self,
        after: usize,
    ) -> Option<&TenFootDetailPanel> {
        self.panels
            .iter()
            .skip(after + 1)
            .find(|panel| !panel.items.is_empty())
    }

    fn focus_for_panel_index(
        &self,
        panel: &TenFootDetailPanel,
        preferred_index: usize,
    ) -> Option<TenFootDetailFocusId> {
        if panel.single_season_actions() {
            return panel
                .playback_focus(0)
                .or_else(|| panel.season_watch_focus());
        }
        let index = preferred_index.min(panel.items.len().saturating_sub(1));
        panel
            .items
            .get(index)
            .map(|item| TenFootDetailFocusId::PanelItem {
                panel: panel.id.clone(),
                item: item.id(),
            })
    }

    fn entry_focus_for_panel_index(
        &self,
        panel: &TenFootDetailPanel,
        preferred_index: usize,
    ) -> Option<TenFootDetailFocusId> {
        if let Some(focus) = panel
            .playback_focus(0)
            .or_else(|| panel.season_watch_focus())
        {
            return Some(focus);
        }
        let card = self.focus_for_panel_index(panel, preferred_index)?;
        match card {
            TenFootDetailFocusId::PanelItem { panel, item }
                if self.heading_reading_panels.contains(&panel) =>
            {
                Some(TenFootDetailFocusId::PanelHeading {
                    panel,
                    item,
                    part: PanelHeadingPart::Title,
                })
            }
            _ => Some(card),
        }
    }

    fn focus_before_panel(
        &self,
        panel_index: usize,
        item_index: usize,
        columns: usize,
    ) -> Option<TenFootDetailFocusId> {
        if let Some(previous) = self.previous_populated_panel(panel_index) {
            self.focus_for_panel_index(
                previous,
                previous.items.len().saturating_sub(columns)
                    + item_index.min(columns - 1),
            )
        } else if !self.sections.is_empty() {
            Some(TenFootDetailFocusId::Metadata(
                self.metadata_pages().saturating_sub(1),
            ))
        } else {
            self.channel_focus().or_else(|| {
                self.focus_for_action_index(item_index.min(columns - 1))
            })
        }
    }

    fn action_index(&self, action: TenFootDetailAction) -> Option<usize> {
        self.actions.iter().position(|spec| spec.action == action)
    }

    fn channel_focus(&self) -> Option<TenFootDetailFocusId> {
        self.channel_media
            .map(TenFootDetailFocusId::ChannelControls)
    }

    fn first_lower_focus(
        &self,
        preferred: usize,
    ) -> Option<TenFootDetailFocusId> {
        self.sections
            .first()
            .map(|_| TenFootDetailFocusId::Metadata(0))
            .or_else(|| self.first_panel_focus_from(0, preferred))
    }

    fn channel_extent(&self, plan: &DetailLayoutPlan) -> f32 {
        if self.channel_media.is_some() || self.channel_height > 0.0 {
            self.channel_height + plan.hero_gap
        } else {
            0.0
        }
    }

    fn focus_for_action_index(
        &self,
        index: usize,
    ) -> Option<TenFootDetailFocusId> {
        let index = index.min(self.actions.len().saturating_sub(1));
        self.actions
            .get(index)
            .map(|spec| TenFootDetailFocusId::Action(spec.action))
    }

    fn panel_item_position(
        &self,
        focus: &TenFootDetailFocusId,
    ) -> Option<(TenFootDetailPanelId, usize, usize)> {
        let (panel, item) = match focus {
            TenFootDetailFocusId::PanelItem { panel, item }
            | TenFootDetailFocusId::PanelHeading { panel, item, .. } => {
                (panel, item)
            }
            _ => return None,
        };
        let panel_ref = self.panel(panel)?;
        let index = panel_ref
            .items
            .iter()
            .position(|candidate| candidate.id() == *item)?;
        Some((panel.clone(), index, panel_ref.items.len()))
    }

    fn season_playback_for_focus(
        &self,
        focus: &TenFootDetailFocusId,
    ) -> Option<(&SeasonPlayback, &DetailActionSpec)> {
        let TenFootDetailFocusId::PanelHeading {
            panel,
            part: PanelHeadingPart::Playback(_),
            ..
        } = focus
        else {
            return None;
        };
        let playback = self.panel(panel)?.season_playback.as_ref()?;
        Some((playback, playback.spec(panel, focus)?))
    }

    /// The Rust action the focused shelf slot shows, if any.
    fn source_for_focus(
        &self,
        focus: &TenFootDetailFocusId,
    ) -> Option<ferrex_presentation::detail_page::DetailActionKind> {
        if let Some((_, spec)) = self.season_playback_for_focus(focus) {
            return spec.source;
        }
        let TenFootDetailFocusId::Action(action) = focus else {
            return None;
        };
        self.actions
            .iter()
            .find(|spec| spec.action == *action)
            .and_then(|spec| spec.source)
    }

    fn activation_for_focus(
        &self,
        focus: &TenFootDetailFocusId,
    ) -> Option<TenFootDetailActivation> {
        if let Some((_, spec)) = self.season_playback_for_focus(focus) {
            return Some(spec.activation.clone());
        }
        match focus {
            TenFootDetailFocusId::PanelHeading {
                panel,
                part: PanelHeadingPart::Watch,
                ..
            } => self
                .contains_focus(focus)
                .then(|| self.panel(panel)?.selected_season())
                .flatten()
                .map(|season| {
                    TenFootDetailActivation::ChooseBulkWatch(MediaID::Season(
                        season,
                    ))
                }),
            TenFootDetailFocusId::Title(_)
            | TenFootDetailFocusId::Description(_)
            | TenFootDetailFocusId::PanelHeading { .. } => None,
            TenFootDetailFocusId::Metadata(_)
            | TenFootDetailFocusId::ChannelControls(_) => None,
            TenFootDetailFocusId::Action(action) => self
                .actions
                .iter()
                .find(|spec| spec.action == *action)
                .map(|spec| spec.activation.clone()),
            TenFootDetailFocusId::PanelItem { panel, item } => self
                .panel(panel)?
                .items
                .iter()
                .find(|candidate| candidate.id() == *item)
                .map(|item| item.activation()),
        }
    }

    fn navigation_panel(
        &self,
        focus: Option<&TenFootDetailFocusId>,
    ) -> Option<&TenFootDetailPanel> {
        match focus {
            Some(
                TenFootDetailFocusId::PanelItem { panel, .. }
                | TenFootDetailFocusId::PanelHeading { panel, .. },
            ) => self.panel(panel),
            Some(
                TenFootDetailFocusId::Action(_)
                | TenFootDetailFocusId::Title(_)
                | TenFootDetailFocusId::Description(_)
                | TenFootDetailFocusId::ChannelControls(_)
                | TenFootDetailFocusId::Metadata(_),
            )
            | None => self
                .panels
                .iter()
                .find(|panel| !panel.items.is_empty())
                .or_else(|| self.panels.first()),
        }
    }

    fn panel_grid_for_focus(
        &self,
        focus: Option<&TenFootDetailFocusId>,
        width: f32,
        plan: &DetailLayoutPlan,
    ) -> (usize, usize) {
        let metrics = self
            .navigation_panel(focus)
            .map(|panel| panel_metrics_for_panel(panel, plan))
            .unwrap_or_else(|| {
                plan.rail.metrics_for(DetailRailCardVariant::StillWide)
            });
        (
            visible_panel_columns_for_metrics(width, plan, metrics),
            panel_rows_for_metrics(metrics),
        )
    }

    fn move_focus(
        &self,
        current: Option<&TenFootDetailFocusId>,
        direction: SpatialDirection,
        columns: usize,
        rows: usize,
    ) -> Option<TenFootDetailFocusId> {
        let rows = rows.max(1);
        let current = current
            .filter(|focus| self.contains_focus(focus))
            .cloned()
            .or_else(|| self.first_focus())?;
        let columns = columns.max(1);

        match current {
            TenFootDetailFocusId::Title(page) => match direction {
                SpatialDirection::Up if page > 0 => {
                    Some(TenFootDetailFocusId::Title(page - 1))
                }
                SpatialDirection::Down if page + 1 < self.title_pages() => {
                    Some(TenFootDetailFocusId::Title(page + 1))
                }
                SpatialDirection::Down => self.title_return_focus(),
                _ => Some(TenFootDetailFocusId::Title(page)),
            },
            TenFootDetailFocusId::Description(page) => match direction {
                SpatialDirection::Up if page > 0 => {
                    Some(TenFootDetailFocusId::Description(page - 1))
                }
                SpatialDirection::Up => self.description_return_focus(),
                SpatialDirection::Down
                    if page + 1 < self.description_pages() =>
                {
                    Some(TenFootDetailFocusId::Description(page + 1))
                }
                SpatialDirection::Down => self
                    .channel_focus()
                    .or_else(|| self.first_lower_focus(0))
                    .or(Some(TenFootDetailFocusId::Description(page))),
                _ => Some(TenFootDetailFocusId::Description(page)),
            },
            TenFootDetailFocusId::Action(action) => {
                let action_index = self.action_index(action).unwrap_or(0);
                match direction {
                    SpatialDirection::Left => {
                        if action_index > 0 {
                            self.focus_for_action_index(action_index - 1)
                        } else {
                            Some(TenFootDetailFocusId::Action(action))
                        }
                    }
                    SpatialDirection::Right => {
                        if action_index + 1 < self.actions.len() {
                            self.focus_for_action_index(action_index + 1)
                        } else {
                            Some(TenFootDetailFocusId::Action(action))
                        }
                    }
                    SpatialDirection::Down => self
                        .has_description()
                        .then_some(TenFootDetailFocusId::Description(0))
                        .or_else(|| self.channel_focus())
                        .or_else(|| self.first_lower_focus(action_index))
                        .or(Some(TenFootDetailFocusId::Action(action))),
                    SpatialDirection::Up => Some(if self.title_pages() > 0 {
                        TenFootDetailFocusId::Title(0)
                    } else {
                        TenFootDetailFocusId::Action(action)
                    }),
                }
            }
            TenFootDetailFocusId::ChannelControls(media) => match direction {
                SpatialDirection::Up => {
                    self.description_last_focus().or_else(|| self.first_focus())
                }
                SpatialDirection::Down => self
                    .first_lower_focus(0)
                    .or(Some(TenFootDetailFocusId::ChannelControls(media))),
                _ => Some(TenFootDetailFocusId::ChannelControls(media)),
            },
            TenFootDetailFocusId::Metadata(page) => match direction {
                SpatialDirection::Up if page > 0 => {
                    Some(TenFootDetailFocusId::Metadata(page - 1))
                }
                SpatialDirection::Up => self
                    .channel_focus()
                    .or_else(|| self.description_last_focus())
                    .or_else(|| self.first_focus()),
                SpatialDirection::Down if page + 1 < self.metadata_pages() => {
                    Some(TenFootDetailFocusId::Metadata(page + 1))
                }
                SpatialDirection::Down => self
                    .first_panel_focus_from(0, 0)
                    .or(Some(TenFootDetailFocusId::Metadata(page))),
                _ => Some(TenFootDetailFocusId::Metadata(page)),
            },
            TenFootDetailFocusId::PanelHeading { panel, item, part } => {
                let panel_index = self.panel_index(&panel)?;
                let item_index = self
                    .panel(&panel)?
                    .items
                    .iter()
                    .position(|candidate| candidate.id() == item)?;
                if part == PanelHeadingPart::Watch {
                    let panel_ref = self.panel(&panel)?;
                    let watch = panel_ref.season_watch_focus();
                    return match direction {
                        SpatialDirection::Left => panel_ref
                            .season_playback
                            .as_ref()
                            .and_then(|p| {
                                panel_ref.playback_focus(
                                    p.actions.len().saturating_sub(1),
                                )
                            })
                            .or(watch),
                        SpatialDirection::Up
                            if self.heading_reading_panels.contains(&panel) =>
                        {
                            Some(TenFootDetailFocusId::PanelHeading {
                                panel,
                                item,
                                part: PanelHeadingPart::Status,
                            })
                        }
                        SpatialDirection::Up => self.focus_before_panel(
                            panel_index,
                            item_index,
                            columns,
                        ),
                        SpatialDirection::Down
                            if panel_ref.single_season_actions() =>
                        {
                            self.next_populated_panel(panel_index)
                                .and_then(|next| {
                                    self.entry_focus_for_panel_index(next, 0)
                                })
                                .or(watch)
                        }
                        SpatialDirection::Down => {
                            self.focus_for_panel_index(panel_ref, item_index)
                        }
                        _ => watch,
                    };
                }
                if let PanelHeadingPart::Playback(action) = part {
                    let panel_ref = self.panel(&panel)?;
                    let playback = panel_ref.season_playback.as_ref()?;
                    let index = playback
                        .actions
                        .iter()
                        .position(|spec| spec.action == action)?;
                    return match direction {
                        SpatialDirection::Left if index > 0 => {
                            panel_ref.playback_focus(index - 1)
                        }
                        SpatialDirection::Right
                            if index + 1 < playback.actions.len() =>
                        {
                            panel_ref.playback_focus(index + 1)
                        }
                        SpatialDirection::Right
                            if panel_ref.season_watch_focus().is_some() =>
                        {
                            panel_ref.season_watch_focus()
                        }
                        SpatialDirection::Up
                            if self.heading_reading_panels.contains(&panel) =>
                        {
                            Some(TenFootDetailFocusId::PanelHeading {
                                panel,
                                item,
                                part: PanelHeadingPart::Status,
                            })
                        }
                        SpatialDirection::Up => self.focus_before_panel(
                            panel_index,
                            item_index,
                            columns,
                        ),
                        SpatialDirection::Down
                            if panel_ref.single_season_actions() =>
                        {
                            self.next_populated_panel(panel_index)
                                .and_then(|next| {
                                    self.entry_focus_for_panel_index(next, 0)
                                })
                                .or_else(|| panel_ref.playback_focus(index))
                        }
                        SpatialDirection::Down => {
                            self.focus_for_panel_index(panel_ref, item_index)
                        }
                        _ => panel_ref.playback_focus(index),
                    };
                }
                let next_part = match (direction, part) {
                    (SpatialDirection::Up, PanelHeadingPart::Status) => {
                        PanelHeadingPart::Range
                    }
                    (SpatialDirection::Up, PanelHeadingPart::Range) => {
                        PanelHeadingPart::Title
                    }
                    (SpatialDirection::Down, PanelHeadingPart::Title) => {
                        PanelHeadingPart::Range
                    }
                    (SpatialDirection::Down, PanelHeadingPart::Range) => {
                        PanelHeadingPart::Status
                    }
                    (SpatialDirection::Down, PanelHeadingPart::Status) => {
                        if let Some(focus) =
                            self.panel(&panel)?.playback_focus(0).or_else(
                                || self.panel(&panel)?.season_watch_focus(),
                            )
                        {
                            return Some(focus);
                        }
                        return Some(TenFootDetailFocusId::PanelItem {
                            panel,
                            item,
                        });
                    }
                    (SpatialDirection::Up, PanelHeadingPart::Title) => {
                        return self.focus_before_panel(
                            panel_index,
                            item_index,
                            columns,
                        );
                    }
                    _ => part,
                };
                Some(TenFootDetailFocusId::PanelHeading {
                    panel,
                    item,
                    part: next_part,
                })
            }
            TenFootDetailFocusId::PanelItem { panel, item } => {
                let panel_index = self.panel_index(&panel)?;
                let panel_ref = self.panel(&panel)?;
                let item_index = panel_ref
                    .items
                    .iter()
                    .position(|candidate| candidate.id() == item)?;
                match direction {
                    SpatialDirection::Left => {
                        if item_index > 0 {
                            self.focus_for_panel_index(
                                panel_ref,
                                item_index - 1,
                            )
                        } else {
                            Some(TenFootDetailFocusId::PanelItem {
                                panel,
                                item,
                            })
                        }
                    }
                    SpatialDirection::Right => {
                        if item_index + 1 < panel_ref.items.len() {
                            self.focus_for_panel_index(
                                panel_ref,
                                item_index + 1,
                            )
                        } else {
                            Some(TenFootDetailFocusId::PanelItem {
                                panel,
                                item,
                            })
                        }
                    }
                    SpatialDirection::Up => {
                        if rows > 1 && item_index >= columns {
                            self.focus_for_panel_index(
                                panel_ref,
                                item_index - columns,
                            )
                        } else if let Some(focus) = panel_ref
                            .playback_focus(0)
                            .or_else(|| panel_ref.season_watch_focus())
                        {
                            Some(focus)
                        } else if self.heading_reading_panels.contains(&panel) {
                            Some(TenFootDetailFocusId::PanelHeading {
                                panel,
                                item,
                                part: PanelHeadingPart::Status,
                            })
                        } else if let Some(previous) = self.focus_before_panel(
                            panel_index,
                            item_index,
                            columns,
                        ) {
                            Some(previous)
                        } else {
                            Some(TenFootDetailFocusId::PanelItem {
                                panel,
                                item,
                            })
                        }
                    }
                    SpatialDirection::Down => {
                        if rows > 1
                            && item_index + columns < panel_ref.items.len()
                        {
                            self.focus_for_panel_index(
                                panel_ref,
                                item_index + columns,
                            )
                        } else if let Some(next_panel) =
                            self.next_populated_panel(panel_index)
                        {
                            self.entry_focus_for_panel_index(
                                next_panel,
                                item_index % columns,
                            )
                        } else {
                            Some(TenFootDetailFocusId::PanelItem {
                                panel,
                                item,
                            })
                        }
                    }
                }
            }
        }
    }

    fn focus_vertical_bounds(
        &self,
        focus: &TenFootDetailFocusId,
        plan: &DetailLayoutPlan,
    ) -> Option<(f32, f32)> {
        match focus {
            TenFootDetailFocusId::Title(_)
            | TenFootDetailFocusId::Description(_)
            | TenFootDetailFocusId::PanelHeading { .. } => None,
            TenFootDetailFocusId::ChannelControls(_) => Some((
                plan.page_padding_y + hero_height(plan) + plan.hero_gap,
                self.channel_height.max(1.0).min(
                    (plan.available_height - 2.0 * scroll_follow_margin(plan))
                        .max(1.0),
                ),
            )),
            TenFootDetailFocusId::Metadata(page) => {
                let offset = *page as f32 * self.metadata_page_height;
                Some((
                    plan.page_padding_y
                        + hero_height(plan)
                        + plan.hero_gap
                        + self.channel_extent(plan)
                        + offset,
                    (self.metadata_height - offset)
                        .min(self.metadata_page_height)
                        .max(1.0),
                ))
            }
            TenFootDetailFocusId::Action(_) => {
                Some((plan.page_padding_y, hero_height(plan)))
            }
            TenFootDetailFocusId::PanelItem { panel, .. } => {
                let panel_index = self.panel_index(panel)?;
                let panel_ref = self.panel(panel)?;
                let panel_height = panel_height_for_panel(
                    panel_ref,
                    plan,
                    &self.native_panel_heights,
                );
                let preceding_height = self
                    .panels
                    .iter()
                    .take(panel_index)
                    .map(|candidate| {
                        panel_height_for_panel(
                            candidate,
                            plan,
                            &self.native_panel_heights,
                        ) + plan.hero_gap
                    })
                    .sum::<f32>();
                let top = plan.page_padding_y
                    + hero_height(plan)
                    + plan.hero_gap
                    + self.channel_extent(plan)
                    + if self.sections.is_empty() {
                        0.0
                    } else {
                        self.metadata_height + plan.hero_gap
                    }
                    + preceding_height;
                Some((top, panel_height))
            }
        }
    }
}

pub fn is_tenfoot_detail_route(state: &State) -> bool {
    state.interface_mode.is_tenfoot()
        && state.is_authenticated
        && matches!(
            state.domains.ui.state.view,
            crate::domains::ui::types::ViewState::MovieDetail { .. }
                | crate::domains::ui::types::ViewState::SeriesDetail { .. }
                | crate::domains::ui::types::ViewState::SeasonDetail { .. }
                | crate::domains::ui::types::ViewState::EpisodeDetail { .. }
        )
}

/// Consume the shared owner's current Detail lifetime; rendering starts no reads.
pub(crate) fn channel_controls_target(state: &State) -> Option<MediaID> {
    if !is_tenfoot_detail_route(state) {
        return None;
    }
    let personal = &state.domains.ui.state.channels.personal;
    let media = match state.domains.ui.state.view {
        crate::domains::ui::types::ViewState::SeriesDetail {
            series_id,
            ..
        } if personal
            .follow_context
            .as_ref()
            .is_some_and(|context| context.series_id == series_id) =>
        {
            MediaID::Series(series_id)
        }
        crate::domains::ui::types::ViewState::MovieDetail {
            movie_id, ..
        } if personal.watch_context == Some(MediaID::Movie(movie_id)) => {
            MediaID::Movie(movie_id)
        }
        crate::domains::ui::types::ViewState::EpisodeDetail {
            episode_id,
            ..
        } if personal.watch_context == Some(MediaID::Episode(episode_id)) => {
            MediaID::Episode(episode_id)
        }
        _ => return None,
    };
    // Only presence of the typed record matters here; the typed yoke lookups
    // resolve the same owner as `get` without deserializing the record.
    let accessor = &state.domains.ui.state.repo_accessor;
    match media {
        MediaID::Movie(_) => accessor.get_movie_yoke(&media).is_ok(),
        MediaID::Series(_) => accessor.get_series_yoke(&media).is_ok(),
        MediaID::Episode(_) => accessor.get_episode_yoke(&media).is_ok(),
        _ => false,
    }
    .then_some(media)
}

pub(crate) fn channel_controls_active(state: &State, media: MediaID) -> bool {
    channel_controls_target(state) == Some(media)
        && state.domains.ui.state.tenfoot_detail.focus_id
            == Some(TenFootDetailFocusId::ChannelControls(media))
}

/// Up from the hero's action row reaches the shared remembered header. Panel
/// movement still uses the owned logical rail graph and scroll following.
pub fn at_header_boundary(state: &State, direction: SpatialDirection) -> bool {
    at_header_boundary_with(state, &TenFootDetailFrame::new(state), direction)
}

/// [`at_header_boundary`] over a frame the caller already built for `state`.
pub(crate) fn at_header_boundary_with(
    state: &State,
    frame: &TenFootDetailFrame,
    direction: SpatialDirection,
) -> bool {
    let data = &frame.data;
    direction == SpatialDirection::Up
        && match state.domains.ui.state.tenfoot_detail.resolved_focus(data) {
            Some(TenFootDetailFocusId::Title(0)) => true,
            Some(TenFootDetailFocusId::Action(_)) => data.title_pages() == 0,
            _ => false,
        }
}

/// One solved layout plan and the detail data built against it, so a D-pad
/// press can answer the header-boundary question and then move focus without
/// rebuilding either. Valid only while `state` is unchanged.
pub(crate) struct TenFootDetailFrame {
    data: TenFootDetailData,
    plan: DetailLayoutPlan,
}

impl TenFootDetailFrame {
    pub(crate) fn new(state: &State) -> Self {
        let plan = tenfoot_detail_layout_plan(state);
        let data = TenFootDetailData::from_state_with_plan(state, &plan);
        Self { data, plan }
    }
}

/// `TenFootDetailMessage::Move` over a frame built for the current state.
pub(crate) fn move_tenfoot_detail_focus(
    state: &mut State,
    frame: TenFootDetailFrame,
    direction: SpatialDirection,
) -> DomainUpdateResult {
    let TenFootDetailFrame { data, plan } = frame;
    let current = state.domains.ui.state.tenfoot_detail.resolved_focus(&data);
    let (columns, rows) = data.panel_grid_for_focus(
        current.as_ref(),
        state.window_size.width,
        &plan,
    );
    let Some(next) =
        data.move_focus(current.as_ref(), direction, columns, rows)
    else {
        return DomainUpdateResult::task(Task::none());
    };
    let (next_columns, next_rows) =
        data.panel_grid_for_focus(Some(&next), state.window_size.width, &plan);
    let fallback_height = plan.available_height;
    let task = {
        let detail = &mut state.domains.ui.state.tenfoot_detail;
        if let (
            Some(TenFootDetailFocusId::Action(action)),
            TenFootDetailFocusId::ChannelControls(_),
        ) = (current.as_ref(), &next)
        {
            detail.channel_opener = Some(*action);
        }
        if let (
            Some(TenFootDetailFocusId::Action(action)),
            TenFootDetailFocusId::Title(_),
        ) = (current.as_ref(), &next)
        {
            detail.title_opener = Some(*action);
        }
        if let (
            Some(TenFootDetailFocusId::Action(action)),
            TenFootDetailFocusId::Description(_),
        ) = (current.as_ref(), &next)
        {
            detail.description_opener = Some(*action);
        }
        if matches!(
            (&current, &next),
            (
                Some(TenFootDetailFocusId::Description(_)),
                TenFootDetailFocusId::ChannelControls(_)
            )
        ) {
            detail.channel_opener = detail.description_opener;
        }
        detail.focus_id = Some(next.clone());
        detail.follow_focus_window(&data, &next, next_columns, next_rows);
        detail.scroll_task_for_focus(&data, &next, &plan, fallback_height)
    };
    DomainUpdateResult::task(task.map(DomainMessage::Ui))
}

fn presentation_active(state: &State) -> bool {
    is_tenfoot_detail_route(state)
        && !state.domains.search.state.presentation.is_open()
        && !state.domains.ui.state.collection_save.visible
        && !crate::domains::ui::collections::authoring::browse_save_visible(
            state,
        )
        && !state.domains.ui.state.tenfoot_shell.confirm_sign_out
        && !super::access::server_editing(state)
        && !crate::domains::ui::shell_ui::tenfoot::editor_active(state)
        && state.windows.player_overlay_state()
            == crate::domains::ui::windows::PlayerOverlayWindowState::Closed
}

fn focus_reveal_id(focus: &TenFootDetailFocusId) -> iced::widget::Id {
    iced::widget::Id::from(format!("tenfoot-detail-focus:{focus:?}"))
}

fn action_shelf_reveal_id(focus: &TenFootDetailFocusId) -> iced::widget::Id {
    iced::widget::Id::from(format!("tenfoot-detail-action-shelf:{focus:?}"))
}

fn reveal_current_focus(
    state: &mut State,
    media: MediaID,
    focus: TenFootDetailFocusId,
    witness: LayoutWitness,
) -> DomainUpdateResult {
    let plan = tenfoot_detail_layout_plan(state);
    let data = TenFootDetailData::from_state_with_plan(state, &plan);
    reveal_current_focus_with(state, &data, &plan, media, focus, witness)
}

/// `data` and `plan` must describe the current `state` (a measurement
/// reducer passes the ones it just finished after storing its measure).
fn reveal_current_focus_with(
    state: &mut State,
    data: &TenFootDetailData,
    plan: &DetailLayoutPlan,
    media: MediaID,
    focus: TenFootDetailFocusId,
    witness: LayoutWitness,
) -> DomainUpdateResult {
    if !presentation_active(state)
        || state.domains.ui.state.tenfoot_shell.header_focus.is_some()
        || !witness.is_current(state)
        || detail_media(state) != Some(media)
        || state.domains.ui.state.tenfoot_detail.resolved_focus(data)
            != Some(focus.clone())
    {
        return DomainUpdateResult::task(Task::none());
    }
    if matches!(
        focus,
        TenFootDetailFocusId::Action(_)
            | TenFootDetailFocusId::Title(_)
            | TenFootDetailFocusId::Description(_)
            | TenFootDetailFocusId::PanelHeading { .. }
            | TenFootDetailFocusId::PanelItem { .. }
    ) {
        let id = state.domains.ui.state.tenfoot_detail.scrollable_id.clone();
        return DomainUpdateResult::task(
            crate::common::input_focus::measure_reveal(
                state,
                focus_reveal_id(&focus),
                id,
            )
            .map(move |measurement| {
                DomainMessage::Ui(
                    TenFootDetailMessage::FocusRevealed {
                        media,
                        focus: focus.clone(),
                        witness: witness.clone(),
                        measurement,
                    }
                    .into(),
                )
            }),
        );
    }
    let task = state.domains.ui.state.tenfoot_detail.scroll_task_for_focus(
        data,
        &focus,
        plan,
        plan.available_height,
    );
    DomainUpdateResult::task(task.map(DomainMessage::Ui))
}

/// Reveal whatever focus `data` resolves to after a measurement reducer
/// stored its measure.
fn reveal_resolved_focus(
    state: &mut State,
    data: &TenFootDetailData,
    plan: &DetailLayoutPlan,
    media: MediaID,
    witness: LayoutWitness,
) -> DomainUpdateResult {
    state
        .domains
        .ui
        .state
        .tenfoot_detail
        .resolved_focus(data)
        .map(|focus| {
            reveal_current_focus_with(state, data, plan, media, focus, witness)
        })
        .unwrap_or_else(|| DomainUpdateResult::task(Task::none()))
}

pub fn update_tenfoot_detail(
    state: &mut State,
    message: TenFootDetailMessage,
) -> DomainUpdateResult {
    match message {
        TenFootDetailMessage::ReadingMeasured {
            kind,
            media,
            width,
            viewport_height,
            scale,
            revision,
            height,
            witness,
        } => {
            // The guards are pure, so the cheap ones run before any data is
            // built. Reading measures do not feed the layout plan, so the one
            // plan stays valid after the measure is stored.
            if !presentation_active(state)
                || !witness.is_current(state)
                || detail_media(state) != Some(media)
                || !height.is_finite()
                || height < 0.0
            {
                return DomainUpdateResult::task(Task::none());
            }
            let plan = tenfoot_detail_layout_plan(state);
            if width != plan.content_width.to_bits()
                || viewport_height != plan.viewport_height.to_bits()
                || scale != plan.scale.to_bits()
            {
                return DomainUpdateResult::task(Task::none());
            }
            let mut data =
                TenFootDetailData::from_state_with_plan(state, &plan);
            if revision != reading_revision(state, &data, kind) {
                return DomainUpdateResult::task(Task::none());
            }
            let measured = DetailReadingMeasure {
                media,
                width,
                viewport_height,
                scale,
                revision,
                height,
            };
            match kind {
                DetailReadingKind::TitleContext => {
                    state
                        .domains
                        .ui
                        .state
                        .tenfoot_detail
                        .title_context_measure = Some(measured)
                }
                DetailReadingKind::Description => {
                    state.domains.ui.state.tenfoot_detail.description_measure =
                        Some(measured)
                }
            }
            data.finish(state, &plan);
            return reveal_resolved_focus(state, &data, &plan, media, witness);
        }
        TenFootDetailMessage::TitleMeasured {
            media,
            width,
            viewport_height,
            scale,
            revision,
            height,
            witness,
        } => {
            // Pure guards, cheap ones first; the title measure does not feed
            // the layout plan, and the title revision needs only base data.
            if !presentation_active(state)
                || !witness.is_current(state)
                || detail_media(state) != Some(media)
                || !height.is_finite()
                || height < 0.0
            {
                return DomainUpdateResult::task(Task::none());
            }
            let plan = tenfoot_detail_layout_plan(state);
            if width != plan.content_width.to_bits()
                || viewport_height != plan.viewport_height.to_bits()
                || scale != plan.scale.to_bits()
            {
                return DomainUpdateResult::task(Task::none());
            }
            let mut data = TenFootDetailData::build_base(state);
            if revision != title_revision(&data.title) {
                return DomainUpdateResult::task(Task::none());
            }
            state.domains.ui.state.tenfoot_detail.title_measure =
                Some((media, width, viewport_height, scale, revision, height));
            data.finish(state, &plan);
            return reveal_resolved_focus(state, &data, &plan, media, witness);
        }
        TenFootDetailMessage::LayoutReady {
            media,
            focus,
            witness,
        } => {
            return reveal_current_focus(state, media, focus, witness);
        }
        TenFootDetailMessage::HeroMeasured {
            media,
            width,
            viewport_height,
            scale,
            height,
            witness,
        } => {
            if !presentation_active(state)
                || !witness.is_current(state)
                || detail_media(state) != Some(media)
                || !height.is_finite()
                || height < 0.0
            {
                return DomainUpdateResult::task(Task::none());
            }
            let plan = tenfoot_detail_layout_plan(state);
            if width != plan.content_width.to_bits()
                || viewport_height != plan.viewport_height.to_bits()
                || scale != plan.scale.to_bits()
            {
                return DomainUpdateResult::task(Task::none());
            }
            state.domains.ui.state.tenfoot_detail.hero_measure =
                Some((media, width, viewport_height, scale, height));
            // The stored hero height feeds the plan's backdrop, so solve again.
            let plan = tenfoot_detail_layout_plan(state);
            let data = TenFootDetailData::from_state_with_plan(state, &plan);
            return reveal_resolved_focus(state, &data, &plan, media, witness);
        }
        TenFootDetailMessage::FocusRevealed {
            media,
            focus,
            witness,
            measurement,
        } => {
            let data = TenFootDetailData::from_state(state);
            if presentation_active(state)
                && state.domains.ui.state.tenfoot_shell.header_focus.is_none()
                && matches!(
                    focus,
                    TenFootDetailFocusId::Action(_)
                        | TenFootDetailFocusId::Title(_)
                        | TenFootDetailFocusId::Description(_)
                        | TenFootDetailFocusId::PanelHeading { .. }
                        | TenFootDetailFocusId::PanelItem { .. }
                )
                && witness.is_current(state)
                && measurement.is_current(state)
                && detail_media(state) == Some(media)
                && state.domains.ui.state.tenfoot_detail.resolved_focus(&data)
                    == Some(focus)
            {
                let detail = &mut state.domains.ui.state.tenfoot_detail;
                detail.scroll_y = measurement.y;
                detail.viewport_height = measurement.viewport_height;
                let id = detail.scrollable_id.clone();
                return DomainUpdateResult::task(measurement.apply(state, id));
            }
            return DomainUpdateResult::task(Task::none());
        }
        TenFootDetailMessage::ChannelCommand { media, message } => {
            if !channel_facade_activation(media, &message)
                || channel_controls_target(state) != Some(media)
            {
                return DomainUpdateResult::task(Task::none());
            }
            let detail = &mut state.domains.ui.state.tenfoot_detail;
            if let Some(TenFootDetailFocusId::Action(action)) =
                detail.focus_id.as_ref()
            {
                detail.channel_opener = Some(*action);
            }
            detail.focus_id =
                Some(TenFootDetailFocusId::ChannelControls(media));
            DomainUpdateResult::task(Task::done(*message))
        }
        TenFootDetailMessage::LeaveChannelControls { media, direction } => {
            if !channel_controls_active(state, media) {
                return DomainUpdateResult::task(Task::none());
            }
            let data = TenFootDetailData::from_state(state);
            let opener = state
                .domains
                .ui
                .state
                .tenfoot_detail
                .channel_opener
                .map(TenFootDetailFocusId::Action)
                .filter(|focus| data.contains_focus(focus))
                .or_else(|| data.first_focus());
            let next = match direction {
                SpatialDirection::Up => opener,
                SpatialDirection::Down => data.first_lower_focus(0).or(opener),
                _ => None,
            };
            return next.map_or_else(
                || DomainUpdateResult::task(Task::none()),
                |focus| {
                    update_tenfoot_detail(
                        state,
                        TenFootDetailMessage::Focus(focus),
                    )
                },
            );
        }
        TenFootDetailMessage::ChannelMeasured {
            media,
            width,
            scale,
            height,
        } => {
            let plan = tenfoot_detail_layout_plan(state);
            if channel_controls_target(state) != Some(media)
                || width != plan.content_width.to_bits()
                || scale != plan.scale.to_bits()
                || !height.is_finite()
                || height < 0.0
            {
                return DomainUpdateResult::task(Task::none());
            }
            state.domains.ui.state.tenfoot_detail.channel_measure =
                Some((media, width, scale, height));
            // The channel measure does not feed the plan solved above.
            let data = TenFootDetailData::from_state_with_plan(state, &plan);
            let detail = &mut state.domains.ui.state.tenfoot_detail;
            let task =
                detail
                    .resolved_focus(&data)
                    .map_or_else(Task::none, |focus| {
                        detail.scroll_task_for_focus(
                            &data,
                            &focus,
                            &plan,
                            plan.available_height,
                        )
                    });
            DomainUpdateResult::task(task.map(DomainMessage::Ui))
        }
        TenFootDetailMessage::MetadataMeasured {
            media,
            width,
            scale,
            height,
        } => {
            let plan = tenfoot_detail_layout_plan(state);
            if detail_media(state) == Some(media)
                && width == plan.content_width.to_bits()
                && scale == plan.scale.to_bits()
                && height.is_finite()
                && height >= 0.0
            {
                state.domains.ui.state.tenfoot_detail.metadata_measure =
                    Some((media, width, scale, height));
            }
            DomainUpdateResult::task(Task::none())
        }
        TenFootDetailMessage::PanelBandMeasured {
            media,
            witness,
            panel,
            width,
            viewport_height,
            scale,
            caption_revision,
            height,
        } => {
            // Pure guards, cheap ones first. Panel identity and captions come
            // from base data; band measures do not feed the layout plan.
            if !presentation_active(state)
                || !witness.is_current(state)
                || detail_media(state) != Some(media)
                || !height.is_finite()
                || height < 0.0
            {
                return DomainUpdateResult::task(Task::none());
            }
            let plan = tenfoot_detail_layout_plan(state);
            if width != plan.content_width.to_bits()
                || viewport_height != plan.viewport_height.to_bits()
                || scale != plan.scale.to_bits()
            {
                return DomainUpdateResult::task(Task::none());
            }
            let mut data = TenFootDetailData::build_base(state);
            if !data.panel(&panel).is_some_and(|current| {
                panel_caption_revision(current) == caption_revision
            }) {
                return DomainUpdateResult::task(Task::none());
            }
            let measures =
                &mut state.domains.ui.state.tenfoot_detail.panel_measures;
            measures.retain(|id, _| data.panel(id).is_some());
            // Keep the tallest visited window while these supplied captions and
            // native width/scale remain current, avoiding window-change jumps.
            let height = measures
                .get(&panel)
                .filter(|old| {
                    old.width == width
                        && old.viewport_height == viewport_height
                        && old.scale == scale
                        && old.caption_revision == caption_revision
                })
                .map_or(height, |old| old.height.max(height));
            measures.insert(
                panel,
                PanelBandMeasure {
                    width,
                    viewport_height,
                    scale,
                    caption_revision,
                    height,
                },
            );
            data.finish(state, &plan);
            let detail = &mut state.domains.ui.state.tenfoot_detail;
            let task =
                detail
                    .resolved_focus(&data)
                    .map_or_else(Task::none, |focus| {
                        detail.scroll_task_for_focus(
                            &data,
                            &focus,
                            &plan,
                            plan.available_height,
                        )
                    });
            DomainUpdateResult::task(task.map(DomainMessage::Ui))
        }
        TenFootDetailMessage::Move(direction) => {
            let frame = TenFootDetailFrame::new(state);
            move_tenfoot_detail_focus(state, frame, direction)
        }
        TenFootDetailMessage::Focus(focus) => {
            let plan = tenfoot_detail_layout_plan(state);
            let data = TenFootDetailData::from_state_with_plan(state, &plan);
            if !data.contains_focus(&focus) {
                return DomainUpdateResult::task(Task::none());
            }
            let (columns, rows) = data.panel_grid_for_focus(
                Some(&focus),
                state.window_size.width,
                &plan,
            );
            let fallback_height = plan.available_height;
            let task = {
                let detail = &mut state.domains.ui.state.tenfoot_detail;
                if matches!(focus, TenFootDetailFocusId::ChannelControls(_))
                    && let Some(TenFootDetailFocusId::Action(action)) =
                        detail.focus_id.as_ref()
                {
                    detail.channel_opener = Some(*action);
                }
                detail.focus_id = Some(focus.clone());
                detail.follow_focus_window(&data, &focus, columns, rows);
                detail.scroll_task_for_focus(
                    &data,
                    &focus,
                    &plan,
                    fallback_height,
                )
            };
            DomainUpdateResult::task(task.map(DomainMessage::Ui))
        }
        TenFootDetailMessage::ActivateFocused => {
            // The view the press was made on: the shelf as last shown.
            let shown = crate::domains::ui::views::detail::page::shown_gate(
                state,
                crate::domains::ui::views::detail::page::DetailSite::TenFoot,
            );
            let season_shown = crate::domains::ui::views::detail::page::shown_gate(
                state, crate::domains::ui::views::detail::page::DetailSite::TenFootSeason);
            let retained =
                state.domains.ui.state.tenfoot_detail.focus_id.clone();
            let data = TenFootDetailData::from_state(state);
            let focus = if matches!(
                retained,
                Some(TenFootDetailFocusId::PanelHeading {
                    part: PanelHeadingPart::Playback(_)
                        | PanelHeadingPart::Watch,
                    ..
                })
            ) {
                retained.filter(|focus| data.contains_focus(focus))
            } else {
                state.domains.ui.state.tenfoot_detail.resolved_focus(&data)
            };
            let shown = if focus.as_ref().is_some_and(|focus| {
                data.season_playback_for_focus(focus).is_some()
            }) {
                season_shown
            } else {
                shown
            };
            let activation = focus
                .as_ref()
                .and_then(|focus| data.activation_for_focus(focus));
            let source = focus
                .as_ref()
                .and_then(|focus| data.source_for_focus(focus));
            if !crate::domains::ui::views::detail::page::pressed(
                state, shown, source,
            ) {
                return DomainUpdateResult::task(Task::none());
            }
            DomainUpdateResult::task(task_for_activation(activation))
        }
        TenFootDetailMessage::ActivateSeason(tap) => {
            let data = TenFootDetailData::from_state(state);
            let activation = admitted_season_activation(state, &data, &tap);
            DomainUpdateResult::task(task_for_activation(activation))
        }
        TenFootDetailMessage::Activate(focus) => {
            let site = if matches!(
                focus,
                TenFootDetailFocusId::PanelHeading {
                    part: PanelHeadingPart::Playback(_),
                    ..
                }
            ) {
                crate::domains::ui::views::detail::page::DetailSite::TenFootSeason
            } else {
                crate::domains::ui::views::detail::page::DetailSite::TenFoot
            };
            let shown = crate::domains::ui::views::detail::page::shown_gate(
                state, site,
            );
            let plan = tenfoot_detail_layout_plan(state);
            let data = TenFootDetailData::from_state_with_plan(state, &plan);
            if !data.contains_focus(&focus) {
                return DomainUpdateResult::task(Task::none());
            }
            let activation = data.activation_for_focus(&focus);
            if !crate::domains::ui::views::detail::page::pressed(
                state,
                shown,
                data.source_for_focus(&focus),
            ) {
                return DomainUpdateResult::task(Task::none());
            }
            {
                let (columns, rows) = data.panel_grid_for_focus(
                    Some(&focus),
                    state.window_size.width,
                    &plan,
                );
                let detail = &mut state.domains.ui.state.tenfoot_detail;
                detail.focus_id = Some(focus.clone());
                detail.follow_focus_window(&data, &focus, columns, rows);
            }
            DomainUpdateResult::task(task_for_activation(activation))
        }
        TenFootDetailMessage::Back => {
            let data = TenFootDetailData::from_state(state);
            let reading_return = match state
                .domains
                .ui
                .state
                .tenfoot_detail
                .resolved_focus(&data)
            {
                Some(TenFootDetailFocusId::Title(_)) => {
                    Some(data.title_return_focus())
                }
                Some(TenFootDetailFocusId::Description(_)) => {
                    Some(data.description_return_focus())
                }
                Some(TenFootDetailFocusId::PanelHeading {
                    panel,
                    item,
                    ..
                }) => {
                    Some(Some(TenFootDetailFocusId::PanelItem { panel, item }))
                }
                _ => None,
            };
            if let Some(reading_return) = reading_return {
                return reading_return
                    .map(|focus| {
                        update_tenfoot_detail(
                            state,
                            TenFootDetailMessage::Focus(focus),
                        )
                    })
                    .unwrap_or_else(|| DomainUpdateResult::task(Task::none()));
            }
            DomainUpdateResult::task(Task::done(DomainMessage::Ui(
                UiShellMessage::NavigateBack.into(),
            )))
        }
        TenFootDetailMessage::Scrolled(viewport) => {
            let offset = viewport.absolute_offset();
            let bounds = viewport.bounds();
            state.domains.ui.state.tenfoot_detail.scroll_y = offset.y;
            state.domains.ui.state.tenfoot_detail.viewport_height =
                bounds.height;
            state
                .domains
                .ui
                .state
                .background_shader_state
                .set_vertical_scroll_px(offset.y);
            DomainUpdateResult::task(Task::none())
        }
    }
}

pub fn view_tenfoot_detail(state: &State) -> Element<'_, UiMessage> {
    // One plan serves both the data's measurements and the layout.
    let plan = tenfoot_detail_layout_plan(state);
    let data = TenFootDetailData::from_state_with_plan(state, &plan);
    let detail_state = &state.domains.ui.state.tenfoot_detail;
    let focused = detail_state.resolved_focus(&data);

    let mut panels: Column<'_, UiMessage> = column![].spacing(plan.hero_gap);
    for panel in &data.panels {
        panels = panels.push(view_panel(
            state,
            detail_state,
            panel,
            focused.as_ref(),
            &plan,
            data.native_panel_heights.get(&panel.id).copied(),
        ));
    }

    let witness = presentation_active(state)
        .then(|| LayoutWitness::capture(state))
        .flatten();
    let hero = view_hero(state, &data, focused.as_ref(), &plan);
    let hero_receipt = detail_media(state).zip(witness.clone());
    let hero_key = hero_receipt.as_ref().map_or_else(
        || "hero:inactive".to_owned(),
        |(media, witness)| format!("hero:{media:?}:{}", witness.key()),
    );
    let width = plan.content_width.to_bits();
    let viewport_height = plan.viewport_height.to_bits();
    let scale = plan.scale.to_bits();
    let hero = measure::observe_height(
        hero,
        hero_key,
        hero_height(&plan),
        move |height| {
            hero_receipt.as_ref().map(|(media, witness)| {
                TenFootDetailMessage::HeroMeasured {
                    media: *media,
                    width,
                    viewport_height,
                    scale,
                    height,
                    witness: witness.clone(),
                }
                .into()
            })
        },
    );
    let mut stage = column![hero];
    if let Some(media) = data.channel_media {
        stage = stage.push(view_channel_controls(state, media, &plan));
    } else if data.channel_height > 0.0 {
        // A hidden owner context must not collapse the caller's measured layout.
        // This retains geometry only, with no facade content or action target.
        stage = stage.push(
            iced::widget::Space::new()
                .height(Length::Fixed(data.channel_height)),
        );
    }
    if !data.sections.is_empty()
        && let Some(media) = detail_media(state)
    {
        let width = plan.content_width.to_bits();
        let scale = plan.scale.to_bits();
        let metadata_focused =
            matches!(focused, Some(TenFootDetailFocusId::Metadata(_)));
        let mut section_sizes = state.domains.ui.state.size_provider.clone();
        section_sizes.font.subtitle = section_sizes.scale_font(28.0);
        let native = container(view_stage_sections(
            &data.sections,
            &plan,
            &section_sizes,
            &[],
        ))
        .style(move |_| container::Style {
            border: Border {
                color: if metadata_focused {
                    theme::MediaServerTheme::TEXT_PRIMARY
                } else {
                    Color::TRANSPARENT
                },
                width: 3.0 * f32::from_bits(scale),
                ..Default::default()
            },
            ..Default::default()
        });
        stage = stage.push(super::components::measure::height(
            native.into(),
            format!("{media:?}:{width}:{scale}"),
            move |height| {
                TenFootDetailMessage::MetadataMeasured {
                    media,
                    width,
                    scale,
                    height,
                }
                .into()
            },
        ));
    }
    let stage = stage
        .push(panels)
        .spacing(plan.hero_gap)
        .width(Length::Fixed(plan.content_width));

    let content = container(stage)
        .width(Length::Fill)
        .center_x(Length::Fill)
        .padding([plan.page_padding_y, plan.page_padding_x]);

    let scroll = scrollable(content)
        .id(detail_state.scrollable_id.clone())
        .on_scroll(|viewport| TenFootDetailMessage::Scrolled(viewport).into())
        .width(Length::Fill)
        .height(Length::Fill);

    let view: Element<'_, UiMessage> = container(scroll)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(tenfoot_surface_style(tenfoot_surface_tokens(
            &plan,
            DetailForegroundSurface::StageField,
            DetailTone::Neutral,
        )))
        .into();
    let receipt = detail_media(state).zip(focused).zip(witness).filter(|_| {
        state.domains.ui.state.tenfoot_shell.header_focus.is_none()
    });
    let observed = receipt.as_ref().map_or_else(
        || "detail-layout:inactive".to_owned(),
        |((media, focus), witness)| {
            format!("detail-layout:{media:?}:{focus:?}:{}", witness.key())
        },
    );
    // Retain the same native scroll subtree when the header or a child takes
    // input. Scene/viewport changes reset the observer receipt, not its child.
    measure::observe_height(view, observed, 0.0, move |_| {
        receipt.as_ref().map(|((media, focus), witness)| {
            TenFootDetailMessage::LayoutReady {
                media: *media,
                focus: focus.clone(),
                witness: witness.clone(),
            }
            .into()
        })
    })
}

fn view_channel_controls<'a>(
    state: &'a State,
    media: MediaID,
    plan: &DetailLayoutPlan,
) -> Element<'a, UiMessage> {
    let controls = match media {
        MediaID::Series(series) => {
            super::channels::follow_control(state, series)
        }
        MediaID::Movie(_) | MediaID::Episode(_) => {
            super::channels::watch_control(state, media)
        }
        MediaID::Season(_) => return iced::widget::Space::new().into(),
    };
    let controls = container(controls)
        .padding(hero_padding(plan))
        .width(Length::Fill)
        .style(tenfoot_surface_style(tenfoot_surface_tokens(
            plan,
            DetailForegroundSurface::ControlShelf,
            DetailTone::Neutral,
        )))
        .into();
    let controls = crate::domains::ui::shell_ui::remote_scope::detail_controls(
        state, media, controls,
    )
    .map(move |message| channel_control_message(media, message));
    let width = plan.content_width.to_bits();
    let scale = plan.scale.to_bits();
    super::components::measure::height(
        controls,
        format!("detail-channels:{media:?}:{width}:{scale}"),
        move |height| {
            TenFootDetailMessage::ChannelMeasured {
                media,
                width,
                scale,
                height,
            }
            .into()
        },
    )
}

/// Only the existing Detail facade actions claim this semantic region.
/// Native scene/focus receipts keep their direct shell route.
fn channel_facade_activation(media: MediaID, message: &DomainMessage) -> bool {
    use crate::domains::ui::channels::{
        ChannelsMessage, authoring::personal::Message,
    };
    let DomainMessage::Ui(UiMessage::Channels(ChannelsMessage::Personal(
        message,
    ))) = message
    else {
        return false;
    };
    match message {
        Message::Follow(series) | Message::OpenFollowing(series) => {
            media == MediaID::Series(*series)
        }
        Message::RefreshFollowing => matches!(media, MediaID::Series(_)),
        Message::Mark(target, _)
        | Message::Undo(target)
        | Message::RefreshWatch(target) => {
            *target == media
                && matches!(media, MediaID::Movie(_) | MediaID::Episode(_))
        }
        Message::RetryWrite(_) => !matches!(media, MediaID::Season(_)),
        _ => false,
    }
}

fn channel_control_message(
    media: MediaID,
    message: DomainMessage,
) -> UiMessage {
    if channel_facade_activation(media, &message) {
        return TenFootDetailMessage::ChannelCommand {
            media,
            message: Box::new(message),
        }
        .into();
    }
    match message {
        DomainMessage::Ui(UiMessage::Channels(
            crate::domains::ui::channels::ChannelsMessage::Personal(_),
        )) => UiMessage::NoOp,
        DomainMessage::Ui(message) => message,
        _ => UiMessage::NoOp,
    }
}

fn reading_action(
    state: &State,
    data: &TenFootDetailData,
) -> Option<TenFootDetailAction> {
    match state.domains.ui.state.tenfoot_detail.focus_id.as_ref() {
        Some(TenFootDetailFocusId::Action(action)) => Some(*action),
        Some(TenFootDetailFocusId::Title(_)) => data.title_action,
        Some(TenFootDetailFocusId::Description(_)) => data.description_action,
        _ => data.actions.first().map(|spec| spec.action),
    }
}
fn reading_revision(
    state: &State,
    data: &TenFootDetailData,
    kind: DetailReadingKind,
) -> u64 {
    let mut hash = DefaultHasher::new();
    match kind {
        DetailReadingKind::TitleContext => {
            data.title.hash(&mut hash);
            let action = reading_action(state, data);
            action.hash(&mut hash);
            if let Some(spec) =
                data.actions.iter().find(|spec| Some(spec.action) == action)
            {
                spec.label.hash(&mut hash);
                spec.subtitle.hash(&mut hash);
            }
        }
        DetailReadingKind::Description => {
            data.subtitle.hash(&mut hash);
            data.metadata.hash(&mut hash);
            data.overview.hash(&mut hash);
            data.notice.hash(&mut hash);
        }
    }
    hash.finish()
}
fn reading_height(
    state: &State,
    plan: &DetailLayoutPlan,
    kind: DetailReadingKind,
    revision: u64,
) -> Option<f32> {
    let detail = &state.domains.ui.state.tenfoot_detail;
    let measured = match kind {
        DetailReadingKind::TitleContext => &detail.title_context_measure,
        DetailReadingKind::Description => &detail.description_measure,
    };
    measured
        .as_ref()
        .filter(|m| {
            Some(m.media) == detail_media(state)
                && m.width == plan.content_width.to_bits()
                && m.viewport_height == plan.viewport_height.to_bits()
                && m.scale == plan.scale.to_bits()
                && m.revision == revision
        })
        .map(|m| m.height)
}
fn observe_reading<'a>(
    state: &State,
    data: &TenFootDetailData,
    plan: &DetailLayoutPlan,
    kind: DetailReadingKind,
    content: Element<'a, UiMessage>,
) -> Element<'a, UiMessage> {
    let receipt = detail_media(state).zip(LayoutWitness::capture(state));
    let revision = reading_revision(state, data, kind);
    let width = plan.content_width.to_bits();
    let viewport_height = plan.viewport_height.to_bits();
    let scale = plan.scale.to_bits();
    let key = receipt.as_ref().map_or_else(
        || "detail-reading:inactive".into(),
        |(media, witness)| {
            format!(
                "detail-reading:{kind:?}:{media:?}:{revision}:{}",
                witness.key()
            )
        },
    );
    measure::observe_height(content, key, 0.0, move |height| {
        receipt.as_ref().map(|(media, witness)| {
            TenFootDetailMessage::ReadingMeasured {
                kind,
                media: *media,
                width,
                viewport_height,
                scale,
                revision,
                height,
                witness: witness.clone(),
            }
            .into()
        })
    })
}
fn view_hero_description<'a>(
    data: &TenFootDetailData,
    plan: &DetailLayoutPlan,
    width: f32,
) -> Element<'a, UiMessage> {
    let gap = plan
        .typography
        .hero_title
        .spacing_after
        .max(plan.typography.hero_eyebrow.spacing_after)
        .clamp(8.0, 18.0);
    let wrap = |role| {
        let mut style = role_text_style(plan, role, width);
        style.overflow = DetailTextOverflow::Wrap;
        style
    };
    let mut copy = Column::new().spacing(gap).width(width);
    if !data.subtitle.is_empty() {
        copy = copy.push(
            styled_text(
                data.subtitle.clone(),
                wrap(DetailTextRole::HeroSubtitle),
            )
            .width(Length::Fill),
        );
    }
    if !data.metadata.is_empty() {
        let style = wrap(DetailTextRole::Metadata);
        let tokens = tenfoot_surface_tokens(
            plan,
            DetailForegroundSurface::MetadataRibbon,
            DetailTone::Neutral,
        );
        let mut pills =
            Row::new().spacing(plan.typography.metrics.metadata_pill_gap);
        for item in &data.metadata {
            pills = pills.push(
                container(
                    styled_text(item.clone(), style).width(Length::Shrink),
                )
                .padding([
                    (style.spacing_after * 0.34).clamp(4.0, 10.0),
                    plan.typography.metrics.metadata_pill_gap.clamp(8.0, 18.0),
                ])
                .max_width(width)
                .style(tenfoot_surface_style(tokens)),
            );
        }
        copy = copy.push(pills.wrap());
    }
    if !data.overview.is_empty() {
        copy = copy.push(
            styled_text(
                data.overview.clone(),
                wrap(DetailTextRole::HeroOverview),
            )
            .width(Length::Fill),
        );
    }
    if let Some(notice) = &data.notice {
        copy = copy.push(
            container(
                styled_text(notice.clone(), wrap(DetailTextRole::NoticeBody))
                    .width(Length::Fill),
            )
            .padding(gap)
            .style(tenfoot_surface_style(tenfoot_surface_tokens(
                plan,
                DetailForegroundSurface::NoticeSlab,
                DetailTone::Warning,
            ))),
        );
    }
    container(copy)
        .id(iced::widget::Id::new("tenfoot-detail-description"))
        .width(width)
        .into()
}

fn view_hero<'a>(
    state: &'a State,
    data: &TenFootDetailData,
    focused: Option<&TenFootDetailFocusId>,
    plan: &DetailLayoutPlan,
) -> Element<'a, UiMessage> {
    let image = view_detail_image(state, &data.image, plan, true);
    let hero_layout = hero_copy_layout(&data.image, plan);
    let hero_measure = hero_layout.width;
    let hero_width = Length::Fixed(hero_measure);

    let constrained_actions = plan.content_width < 560.0 * plan.scale;
    let edge_width = if constrained_actions {
        (40.0 * plan.scale).min(hero_measure * 0.08)
    } else {
        40.0 * plan.scale
    };
    let edge_label_size = (28.0 * plan.scale).min(edge_width * 0.8);
    let action_gap = if constrained_actions {
        plan.action_cluster.gap.min(hero_measure * 0.025)
    } else {
        plan.action_cluster.gap
    };
    // Count the window with the same couch-sized width used to render it.
    // Counting smaller nominal buttons first can split a focused Resume word.
    let action_width = plan.action_cluster.button_width.max(132.0 * plan.scale);
    let visible_actions = ((hero_measure - edge_width * 2.0
        + plan.action_cluster.gap)
        / (action_width + plan.action_cluster.gap))
        .floor()
        .max(1.0) as usize;
    let selected_action = focused.and_then(|focus| match focus {
        TenFootDetailFocusId::Action(action) => data.action_index(*action),
        TenFootDetailFocusId::Title(_) => data
            .title_action
            .and_then(|action| data.action_index(action)),
        TenFootDetailFocusId::Description(_) => data
            .description_action
            .and_then(|action| data.action_index(action)),
        _ => None,
    });
    let start = super::home::bounded_window_start(
        0,
        selected_action,
        data.actions.len(),
        visible_actions,
    );
    let end = (start + visible_actions).min(data.actions.len());
    let mut action_plan = plan.clone();
    action_plan.action_cluster.button_width = action_width;
    if visible_actions == 1 {
        let edges =
            usize::from(start > 0) + usize::from(end < data.actions.len());
        let available =
            (hero_measure - edges as f32 * (edge_width + action_gap)).max(1.0);
        action_plan.action_cluster.button_width = action_width.min(available);
    }
    if constrained_actions {
        action_plan.typography.action_label.overflow = DetailTextOverflow::Wrap;
        action_plan.typography.tenfoot_focus_label.overflow =
            DetailTextOverflow::Wrap;
    }
    let mut action_row = Row::new()
        .spacing(action_gap)
        .align_y(iced::Alignment::Center);
    if start > 0 {
        action_row = action_row.push(
            button(text("‹").size(edge_label_size))
                .width(edge_width)
                .on_press(
                    TenFootDetailMessage::Focus(TenFootDetailFocusId::Action(
                        data.actions[start - 1].action,
                    ))
                    .into(),
                )
                .style(theme::Button::Text.style()),
        );
    }
    for spec in &data.actions[start..end] {
        let focus_id = TenFootDetailFocusId::Action(spec.action);
        let is_focused = focused == Some(&focus_id);
        action_row = action_row.push(focusable_action_button(
            spec,
            focus_id,
            is_focused,
            &action_plan,
        ));
    }
    if end < data.actions.len() {
        action_row = action_row.push(
            button(text("›").size(edge_label_size))
                .width(edge_width)
                .on_press(
                    TenFootDetailMessage::Focus(TenFootDetailFocusId::Action(
                        data.actions[end].action,
                    ))
                    .into(),
                )
                .style(theme::Button::Text.style()),
        );
    }
    let action_shelf_tokens = tenfoot_surface_tokens(
        plan,
        DetailForegroundSurface::ControlShelf,
        DetailTone::Neutral,
    );
    let compact = plan.available_height < 520.0 * plan.scale;
    let action_focus = focused
        .filter(|focus| matches!(focus, TenFootDetailFocusId::Action(_)));
    let mut action_shelf = container(action_row)
        .padding([action_shelf_padding(plan), 0.0])
        .width(Length::Shrink)
        .style(tenfoot_surface_style(action_shelf_tokens));
    if let Some(focus) = action_focus {
        // The shelf includes the existing focus-paint breathing room, unlike
        // the bare button whose outline can sit flush against the viewport.
        action_shelf = action_shelf.id(if compact {
            action_shelf_reveal_id(focus)
        } else {
            focus_reveal_id(focus)
        });
    }
    let text_gap = plan
        .typography
        .hero_title
        .spacing_after
        .max(plan.typography.hero_eyebrow.spacing_after)
        .clamp(8.0, 18.0);
    let mut title_style =
        role_text_style(plan, DetailTextRole::HeroTitle, hero_measure);
    {
        // The existing vertical surface must retain every supplied title word.
        // A fixed line budget otherwise discards the rest at large scales.
        title_style.overflow = DetailTextOverflow::Wrap;
    }
    let title =
        container(budgeted_text(data.title.clone(), title_style, hero_width))
            .id(iced::widget::Id::new("tenfoot-detail-title"))
            .into();
    let title_receipt = detail_media(state).zip(LayoutWitness::capture(state));
    let revision = title_revision(&data.title);
    let width = plan.content_width.to_bits();
    let viewport_height = plan.viewport_height.to_bits();
    let scale = plan.scale.to_bits();
    let title_key = title_receipt.as_ref().map_or_else(
        || "detail-title:inactive".into(),
        |(media, witness)| {
            format!("detail-title:{media:?}:{revision}:{}", witness.key())
        },
    );
    let title = measure::observe_height(title, title_key, 0.0, move |height| {
        title_receipt.as_ref().map(|(media, witness)| {
            TenFootDetailMessage::TitleMeasured {
                media: *media,
                width,
                viewport_height,
                scale,
                revision,
                height,
                witness: witness.clone(),
            }
            .into()
        })
    });
    let title_target = focused
        .filter(|_| state.domains.ui.state.tenfoot_shell.header_focus.is_none())
        .and_then(|focus| {
            let TenFootDetailFocusId::Title(page) = focus else {
                return None;
            };
            if !data.contains_focus(focus) {
                return None;
            }
            let top = *page as f32 * data.title_page_height;
            Some((
                focus_reveal_id(focus),
                iced::Rectangle {
                    x: 0.0,
                    y: top / data.title_height,
                    width: 1.0,
                    height: (data.title_height - top)
                        .min(data.title_page_height)
                        / data.title_height,
                },
            ))
        });
    let title = measure::focus_fraction(title, title_target, plan.scale);
    // One stable title/action context in visual and directional order.
    let group = container(column![title, action_shelf].spacing(text_gap))
        .width(hero_width)
        .id(iced::widget::Id::new("tenfoot-detail-title-context"));
    let group = observe_reading(
        state,
        data,
        plan,
        DetailReadingKind::TitleContext,
        group.into(),
    );
    let title_group = measure::reveal_group(
        group,
        action_focus.map(|focus| {
            (focus_reveal_id(focus), action_shelf_reveal_id(focus))
        }),
        plan.available_height,
    );
    let description = view_hero_description(data, plan, hero_measure);
    let description = observe_reading(
        state,
        data,
        plan,
        DetailReadingKind::Description,
        description,
    );
    let description_target = focused.and_then(|focus| {
        let TenFootDetailFocusId::Description(page) = focus else {
            return None;
        };
        if data.description_height <= 0.0 || !data.contains_focus(focus) {
            return None;
        }
        let top = *page as f32 * data.description_stride;
        Some((
            focus_reveal_id(focus),
            iced::Rectangle {
                x: 0.0,
                y: top / data.description_height,
                width: 1.0,
                height: (data.description_height - top)
                    .min(data.description_page_height)
                    / data.description_height,
            },
        ))
    });
    let description =
        measure::focus_fraction(description, description_target, plan.scale);
    let text_column = column![
        budgeted_text(
            data.eyebrow.clone(),
            role_text_style(plan, DetailTextRole::HeroEyebrow, hero_measure),
            hero_width
        ),
        title_group,
        description,
    ]
    .spacing(text_gap)
    .width(hero_width);

    let content: Element<'a, UiMessage> = if hero_layout.stacked {
        column![image, text_column].spacing(plan.hero_gap).into()
    } else {
        row![image, text_column]
            .spacing(plan.hero_gap)
            .align_y(if compact {
                iced::Alignment::Start
            } else {
                iced::Alignment::End
            })
            .into()
    };
    container(content)
        // Text and the primary actions may exceed the artwork budget at short
        // heights/large scale. Grow in the existing vertical scroll surface.
        .height(Length::Shrink)
        .width(Length::Fill)
        .padding(hero_padding(plan))
        .clip(true)
        .style(tenfoot_surface_style(tenfoot_surface_tokens(
            plan,
            DetailForegroundSurface::ProjectionShelf,
            DetailTone::Neutral,
        )))
        .into()
}

fn focusable_action_button<'a>(
    spec: &DetailActionSpec,
    focus_id: TenFootDetailFocusId,
    focused: bool,
    plan: &DetailLayoutPlan,
) -> Element<'a, UiMessage> {
    let text_width = Length::Fixed(action_button_text_measure(plan));
    let mut content =
        Column::new()
            .align_x(iced::Alignment::Center)
            .push(budgeted_text(
                spec.label.clone(),
                action_label_style_for_focus(plan, focused),
                text_width,
            ));
    let button_height = if spec.subtitle.is_empty() {
        let label = action_label_style_for_focus(plan, false);
        let focused_label = action_label_style_for_focus(plan, true);
        text_budget_height(label)
            .unwrap_or(label.line_height_px())
            .max(
                text_budget_height(focused_label)
                    .unwrap_or(focused_label.line_height_px()),
            )
            + action_button_padding(plan)[0] * 2.0
    } else {
        content = content.push(budgeted_text(
            spec.subtitle.clone(),
            action_subtitle_style(plan),
            text_width,
        ));
        content = content.spacing(action_text_spacing(plan));
        plan.action_cluster.button_height
    };

    let button_element = button(content)
        .padding(action_button_padding(plan))
        .width(Length::Fixed(plan.action_cluster.button_width))
        .height(
            if matches!(
                action_label_style_for_focus(plan, focused).overflow,
                DetailTextOverflow::Wrap
            ) {
                Length::Shrink
            } else {
                Length::Fixed(button_height)
            },
        )
        .style(tenfoot_button_style(
            tenfoot_surface_tokens(
                plan,
                DetailForegroundSurface::ControlShelf,
                action_tone(spec.action),
            ),
            action_tone(spec.action),
            focused,
        ))
        .on_press(TenFootDetailMessage::Activate(focus_id.clone()).into());

    button_element.into()
}

fn view_season_playback<'a>(
    panel: &TenFootDetailPanel,
    focused: Option<&TenFootDetailFocusId>,
    plan: &DetailLayoutPlan,
) -> Option<Element<'a, UiMessage>> {
    let playback = panel.season_playback.as_ref();
    let watch_focus = panel.season_watch_focus();
    if playback.is_none_or(|p| p.actions.is_empty()) && watch_focus.is_none() {
        return None;
    }
    let mut controls =
        Row::new().spacing(plan.typography.metrics.metadata_pill_gap);
    let mut copy_style = panel_header_caption_style(plan);
    copy_style.overflow = DetailTextOverflow::Wrap;
    copy_style.measure =
        (plan.content_width - 2.0 * panel_band_padding(plan) - 32.0).max(1.0);
    for (playback, spec) in playback
        .into_iter()
        .flat_map(|p| p.actions.iter().map(move |s| (p, s)))
    {
        let focus = playback.focus(&panel.id, spec.action);
        let mut label = Column::new().push(budgeted_text(
            spec.label.clone(),
            copy_style,
            Length::Shrink,
        ));
        if !spec.subtitle.is_empty() {
            label = label.push(budgeted_text(
                spec.subtitle.clone(),
                copy_style,
                Length::Shrink,
            ));
        }
        let button = button(container(label).max_width(copy_style.measure))
            .padding([8.0, 16.0])
            .style(tenfoot_button_style(
                tenfoot_surface_tokens(
                    plan,
                    DetailForegroundSurface::ControlShelf,
                    DetailTone::Neutral,
                ),
                DetailTone::Neutral,
                focused == Some(&focus),
            ))
            .on_press(
                TenFootDetailMessage::ActivateSeason(SeasonPlaybackTap {
                    focus,
                    gate: playback.gate,
                })
                .into(),
            );
        controls = controls.push(view_panel_heading_part(
            button.into(),
            &panel.id,
            focused,
            PanelHeadingPart::Playback(spec.action),
            plan,
        ));
    }
    if let Some(focus) = watch_focus {
        let button =
            button(budgeted_text("Watch season…", copy_style, Length::Shrink))
                .padding([8.0, 16.0])
                .style(tenfoot_button_style(
                    tenfoot_surface_tokens(
                        plan,
                        DetailForegroundSurface::ControlShelf,
                        DetailTone::Neutral,
                    ),
                    DetailTone::Neutral,
                    focused == Some(&focus),
                ))
                .on_press(TenFootDetailMessage::Activate(focus).into());
        controls = controls.push(view_panel_heading_part(
            button.into(),
            &panel.id,
            focused,
            PanelHeadingPart::Watch,
            plan,
        ));
    }
    Some(controls.wrap().into())
}

fn view_panel<'a>(
    state: &'a State,
    detail_state: &TenFootDetailState,
    panel: &TenFootDetailPanel,
    focused: Option<&TenFootDetailFocusId>,
    plan: &DetailLayoutPlan,
    measured_height: Option<f32>,
) -> Element<'a, UiMessage> {
    let metrics = panel_metrics_for_panel(panel, plan);
    let columns = visible_panel_columns_for_metrics(
        state.window_size.width,
        plan,
        metrics,
    );
    let rows = panel_rows_for_metrics(metrics);
    // Header only: cards are converted below for the visible window alone.
    let rail = panel.media_rail_header();
    let total = panel.items.len();
    let focused_index = focused.and_then(|focus| match focus {
        TenFootDetailFocusId::PanelItem {
            panel: focused_panel,
            item,
        }
        | TenFootDetailFocusId::PanelHeading {
            panel: focused_panel,
            item,
            ..
        } if *focused_panel == panel.id => panel
            .items
            .iter()
            .position(|candidate| candidate.id() == *item),
        _ => None,
    });
    let start = bounded_panel_window_start(
        detail_state.panel_window_start(&panel.id, total, columns, rows),
        focused_index.or_else(|| {
            panel.items.iter().position(|item| item.rail_item.selected)
        }),
        total,
        columns,
        rows,
    );
    let visible_count = columns.max(1) * rows;
    let end = (start + visible_count).min(total);

    let range_label = if total == 0 {
        "0".to_string()
    } else {
        format!("{}–{} of {}", start + 1, end, total)
    };

    let before_after = before_after_copy(start, end, total);
    let constrained = panel_needs_heading_reading(panel, plan);
    let mut header_title_style = panel_header_title_style(plan);
    let mut header_caption_style = panel_header_caption_style(plan);
    if constrained {
        let header_width =
            (plan.content_width - 2.0 * panel_band_padding(plan)).max(1.0);
        header_title_style.measure = header_width;
        header_title_style.overflow = DetailTextOverflow::Wrap;
        header_caption_style.measure = (header_width - 20.0).max(1.0);
        header_caption_style.overflow = DetailTextOverflow::Wrap;
    }
    let metadata_tokens = tenfoot_surface_tokens(
        plan,
        DetailForegroundSurface::MetadataRibbon,
        DetailTone::Neutral,
    );
    let header_title = container(budgeted_text(
        panel.id.title(),
        header_title_style,
        Length::Fixed(header_title_style.measure),
    ))
    .width(Length::Fill);
    let range_pill = container(budgeted_text(
        range_label,
        header_caption_style,
        Length::Fixed(header_caption_style.measure),
    ))
    .padding([4.0, 10.0])
    .style(tenfoot_surface_style(metadata_tokens));
    let before_after_pill = container(budgeted_text(
        before_after,
        header_caption_style,
        Length::Fixed(header_caption_style.measure),
    ))
    .padding([4.0, 10.0])
    .style(tenfoot_surface_style(metadata_tokens));

    let header: Element<'a, UiMessage> = if panel.single_season_actions() {
        container(budgeted_text(
            panel
                .season_playback
                .as_ref()
                .map(|playback| {
                    panel
                        .items
                        .iter()
                        .find(|item| {
                            item.id
                                == TenFootDetailItemId::Season(playback.season)
                        })
                        .map(|item| item.rail_item.title.clone())
                        .unwrap_or_else(|| "Season".into())
                })
                .unwrap_or_else(|| "Season".into()),
            header_title_style,
            Length::Fill,
        ))
        .into()
    } else if constrained {
        column![
            view_panel_heading_part(
                header_title.into(),
                &panel.id,
                focused,
                PanelHeadingPart::Title,
                plan
            ),
            view_panel_heading_part(
                range_pill.into(),
                &panel.id,
                focused,
                PanelHeadingPart::Range,
                plan
            ),
            view_panel_heading_part(
                before_after_pill.into(),
                &panel.id,
                focused,
                PanelHeadingPart::Status,
                plan
            ),
        ]
        .spacing(plan.typography.metrics.metadata_pill_gap)
        .into()
    } else {
        row![header_title, range_pill, before_after_pill]
            .spacing(plan.typography.metrics.metadata_pill_gap)
            .align_y(iced::Alignment::Center)
            .wrap()
            .into()
    };

    let body_height = panel_body_height_for_metrics(plan, metrics);
    let body: Element<'a, UiMessage> = if panel.items.is_empty() {
        let empty_style = panel_empty_message_style(plan);
        container(budgeted_text(
            rail.empty_message
                .clone()
                .unwrap_or_else(|| panel.empty_message.clone()),
            empty_style,
            Length::Fixed(empty_style.measure),
        ))
        .width(Length::Fill)
        .height(Length::Fixed(body_height))
        .padding(panel_body_padding(plan))
        .align_y(iced::Alignment::Center)
        .style(tenfoot_surface_style(tenfoot_surface_tokens(
            plan,
            DetailForegroundSurface::EmptyState,
            DetailTone::Muted,
        )))
        .into()
    } else {
        // `start <= end <= total` (the window start is bounded by `total`).
        let mut grid = Column::new().spacing(metrics.gap);
        for row_items in panel.items[start..end].chunks(columns.max(1)) {
            let mut row = Row::new().spacing(metrics.gap);
            for item in row_items {
                let focus_id = TenFootDetailFocusId::PanelItem {
                    panel: panel.id.clone(),
                    item: item.id(),
                };
                let is_focused = focused == Some(&focus_id);
                row = row.push(view_panel_card(
                    &rail,
                    &item.media_rail_item(&panel.id),
                    focus_id,
                    is_focused,
                    metrics,
                    plan,
                    &state.domains.ui.state.size_provider,
                ));
            }
            grid = grid.push(row);
        }

        container(grid)
            .width(Length::Fill)
            .height(Length::Shrink)
            .padding(panel_body_padding(plan))
            .into()
    };

    let mut band = column![header]
        .spacing(panel_header_body_gap(plan))
        .width(Length::Fill);
    if let Some(controls) = view_season_playback(panel, focused, plan) {
        band = band.push(controls);
    }
    if !panel.single_season_actions() {
        band = band.push(body);
    }

    let minimum = if panel.single_season_actions() {
        panel_header_height(plan)
    } else {
        panel_height_for_metrics(plan, metrics)
    };
    let height = minimum.max(measured_height.unwrap_or(0.0));
    let native = container(band)
        .width(Length::Fill)
        .height(Length::Shrink)
        .padding(panel_band_padding(plan))
        .clip(true)
        .style(tenfoot_surface_style(tenfoot_surface_tokens(
            plan,
            DetailForegroundSurface::RailBand,
            DetailTone::Neutral,
        )))
        .into();
    let Some((media, witness)) =
        detail_media(state).zip(LayoutWitness::capture(state))
    else {
        return native;
    };
    let caption_revision = panel_caption_revision(panel);
    let panel = panel.id.clone();
    let width = plan.content_width.to_bits();
    let viewport_height = plan.viewport_height.to_bits();
    let scale = plan.scale.to_bits();
    super::components::measure::height_at_least(
        native,
        format!(
            "{panel:?}:{width}:{viewport_height}:{scale}:{caption_revision}"
        ),
        height,
        move |height| {
            TenFootDetailMessage::PanelBandMeasured {
                media,
                witness: witness.clone(),
                panel: panel.clone(),
                width,
                viewport_height,
                scale,
                caption_revision,
                height,
            }
            .into()
        },
    )
}

fn view_panel_heading_part<'a>(
    content: Element<'a, UiMessage>,
    panel: &TenFootDetailPanelId,
    focused: Option<&TenFootDetailFocusId>,
    part: PanelHeadingPart,
    plan: &DetailLayoutPlan,
) -> Element<'a, UiMessage> {
    let target = focused.and_then(|focus| match focus {
        TenFootDetailFocusId::PanelHeading {
            panel: current,
            part: current_part,
            ..
        } if current == panel && *current_part == part => Some((
            focus_reveal_id(focus),
            iced::Rectangle {
                x: 0.0,
                y: 0.0,
                width: 1.0,
                height: 1.0,
            },
        )),
        _ => None,
    });
    measure::focus_fraction(content, target, plan.scale)
}

fn view_panel_card<'a>(
    rail: &DetailMediaRail,
    item: &DetailMediaRailItem,
    focus_id: TenFootDetailFocusId,
    focused: bool,
    metrics: DetailRailMetrics,
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
) -> Element<'a, UiMessage> {
    let is_profile = matches!(item.artwork, DetailArtwork::Profile { .. });
    let priority = if focused {
        Priority::Visible
    } else {
        Priority::Preload
    };
    let caption_id =
        iced::widget::Id::from(format!("tenfoot-detail-caption:{focus_id:?}"));
    let card = if is_profile {
        view_credit_card(
            rail,
            item,
            metrics,
            plan,
            priority,
            caption_id.clone(),
        )
    } else {
        crate::domains::ui::views::detail::components::view_detail_media_rail_card_with_native_caption(
            rail, item, metrics, plan, sizes, priority, caption_id.clone(),
        )
    };
    let native_style = tenfoot_button_style(
        tenfoot_surface_tokens(
            plan,
            DetailForegroundSurface::RailBand,
            DetailTone::Neutral,
        ),
        DetailTone::Neutral,
        focused,
    );

    let button_element = button(
        container(card)
            .width(Length::Fill)
            .height(Length::Shrink)
            .align_x(iced::Alignment::Center)
            .align_y(iced::Alignment::Center),
    )
    .padding(0)
    .width(Length::Fixed(metrics.card_width))
    .height(Length::Shrink)
    .style(move |theme, status| {
        let mut style = native_style(theme, status);
        if is_profile && !focused {
            style.background = Some(Background::Color(super::components::INK));
        }
        style
    })
    .on_press(
        if matches!(
            rail.activation_policy,
            DetailRailActivationPolicy::Disabled
        ) {
            TenFootDetailMessage::Focus(focus_id.clone())
        } else {
            TenFootDetailMessage::Activate(focus_id.clone())
        }
        .into(),
    );

    let target = focused.then(|| focus_reveal_id(&focus_id));
    measure::reveal_group(
        button_element.into(),
        target.map(|id| (id, caption_id)),
        plan.available_height,
    )
}

fn view_credit_card(
    rail: &DetailMediaRail,
    item: &DetailMediaRailItem,
    metrics: DetailRailMetrics,
    plan: &DetailLayoutPlan,
    priority: Priority,
    caption_id: iced::widget::Id,
) -> Element<'static, UiMessage> {
    let DetailArtwork::Profile {
        media_uuid,
        image_id,
        ..
    } = &item.artwork
    else {
        unreachable!("credit cards use the supplied native profile artwork");
    };
    let mut image = image_for(*media_uuid)
        .iid(*image_id)
        .skip_request(image_id.is_none())
        .request_size(item.request_size().unwrap_or_else(ImageSize::profile))
        .display_size(metrics.art_width, metrics.art_height)
        .radius(3.0 * plan.scale)
        .priority(priority)
        .placeholder(lucide_icons::Icon::User)
        .context_menu(false)
        .tight_bounds()
        .no_animation()
        .item_identity(format!("{}:{}", rail.stable_key, item.stable_id));
    if let Some(key) = &rail.carousel_key {
        image = image.carousel_key(key.clone());
    }
    // Leave shader title/meta unset: native wrapping supplies the one caption.
    let caption_width = (metrics.card_width - 24.0 * plan.scale).max(1.0);
    let captions = column![
        styled_text(
            item.title.clone(),
            role_text_style(plan, DetailTextRole::CastName, caption_width)
        )
        .width(Length::Fill)
        .color(super::components::PRIMARY),
        styled_text(
            item.meta.clone().unwrap_or_default(),
            role_text_style(plan, DetailTextRole::CastRole, caption_width)
        )
        .width(Length::Fill)
        .color(super::components::MUTED),
    ]
    .spacing(4.0 * plan.scale);
    column![
        image,
        container(captions)
            .id(caption_id)
            .width(Length::Fill)
            .padding(12.0 * plan.scale),
    ]
    .width(Length::Fixed(metrics.card_width))
    .align_x(iced::Alignment::Center)
    .into()
}

fn hero_image_size(image: &DetailImage, plan: &DetailLayoutPlan) -> (f32, f32) {
    match image {
        DetailImage::Still { .. } => {
            let max_width = (plan.content_width
                * HERO_STILL_MAX_CONTENT_FRACTION)
                .max(plan.hero_art.width)
                .max(1.0);
            let desired_height = (plan.hero_art.height * 0.70).max(1.0);
            let desired_width = desired_height * HERO_STILL_ASPECT;
            if desired_width > max_width {
                (max_width, max_width / HERO_STILL_ASPECT)
            } else {
                (desired_width, desired_height)
            }
        }
        DetailImage::Poster { .. } | DetailImage::None => {
            (plan.hero_art.width, plan.hero_art.height)
        }
    }
}

fn view_detail_image<'a>(
    state: &'a State,
    image: &DetailImage,
    plan: &DetailLayoutPlan,
    priority_visible: bool,
) -> Element<'a, UiMessage> {
    let (width, height) = hero_image_size(image, plan);
    match image {
        DetailImage::Poster {
            media_uuid,
            iid,
            placeholder,
        } => {
            let (face, rotation_y) = poster_menu_face(state, *media_uuid);
            let mut poster = image_for(*media_uuid)
                .iid(*iid)
                .skip_request(iid.is_none())
                .request_size(ImageSize::Poster(
                    state.domains.settings.display.detail_poster_quality,
                ))
                .display_size(width, height)
                .radius(plan.hero_art.corner_radius)
                .priority(if priority_visible {
                    Priority::Visible
                } else {
                    Priority::Preload
                })
                .placeholder(*placeholder)
                .tight_bounds()
                .animation_behavior(AnimationBehavior::flip_then_fade())
                .face(face);

            if let Some(rotation_y) = rotation_y {
                poster = poster.rotation_y(rotation_y);
            }

            poster.into()
        }
        DetailImage::Still { media_uuid, iid } => image_for(*media_uuid)
            .iid(*iid)
            .skip_request(iid.is_none())
            .request_size(ImageSize::thumbnail())
            .display_size(width, height)
            .radius(plan.hero_art.corner_radius)
            .priority(if priority_visible {
                Priority::Visible
            } else {
                Priority::Preload
            })
            .placeholder(lucide_icons::Icon::Clapperboard)
            .tight_bounds()
            .no_animation()
            .into(),
        DetailImage::None => container(iced::widget::Space::new())
            .width(Length::Fixed(width))
            .height(Length::Fixed(height))
            .align_x(iced::Alignment::Center)
            .align_y(iced::Alignment::Center)
            .style(tenfoot_surface_style(tenfoot_surface_tokens(
                plan,
                DetailForegroundSurface::EmptyState,
                DetailTone::Muted,
            )))
            .into(),
    }
}

fn poster_menu_face(
    state: &State,
    poster_id: Uuid,
) -> (PosterFace, Option<f32>) {
    let instance_key = PosterInstanceKey::standalone(poster_id);
    if let Some(menu_state) =
        state.domains.ui.state.poster_menu_states.get(&instance_key)
    {
        (menu_state.face_from_angle(), Some(menu_state.angle))
    } else if state.domains.ui.state.poster_menu_open.as_ref()
        == Some(&instance_key)
    {
        (PosterFace::Back, Some(std::f32::consts::PI))
    } else {
        (PosterFace::Front, None)
    }
}

fn action_specs(
    primary: Option<TenFootDetailActivation>,
    primary_label: &'static str,
    primary_subtitle: &'static str,
    start_over: Option<TenFootDetailActivation>,
) -> Vec<DetailActionSpec> {
    let mut actions = Vec::new();
    if let Some(activation) = primary {
        actions.push(DetailActionSpec {
            action: TenFootDetailAction::Primary,
            label: primary_label.to_string(),
            subtitle: primary_subtitle.to_string(),
            activation,
            source: None,
        });
    }
    if let Some(activation) = start_over {
        actions.push(DetailActionSpec {
            action: TenFootDetailAction::StartOver,
            label: "Start Over".to_string(),
            subtitle: String::new(),
            activation,
            source: None,
        });
    }
    actions.push(DetailActionSpec {
        action: TenFootDetailAction::Back,
        label: "Back".to_string(),
        subtitle: String::new(),
        activation: TenFootDetailActivation::Back,
        source: None,
    });
    actions
}

/// D10-D12 on the ten-foot detail: the Rust action set in the shelf's slots.
/// A disabled action keeps its slot, inert, with its reason as the subtitle
/// (I4). Save and Play in MPV are not part of this shelf.
fn tenfoot_actions(
    state: &State,
    kind: ferrex_presentation::detail_page::DetailKind,
    playback: ferrex_presentation::detail_page::PlaybackFacts,
    targets: crate::domains::ui::views::detail::page::Targets,
) -> Vec<DetailActionSpec> {
    tenfoot_shelf(state, kind, playback, targets).0
}

/// [`tenfoot_actions`] plus Rust's status note where the shelf shows one:
/// the D12 note beside Play from beginning when episode progress could not
/// be read.
fn tenfoot_shelf(
    state: &State,
    kind: ferrex_presentation::detail_page::DetailKind,
    playback: ferrex_presentation::detail_page::PlaybackFacts,
    targets: crate::domains::ui::views::detail::page::Targets,
) -> (Vec<DetailActionSpec>, Option<String>) {
    let (actions, note, _) = tenfoot_shelf_at(
        state,
        crate::domains::ui::views::detail::page::DetailSite::TenFoot,
        kind,
        playback,
        targets,
    );
    (actions, note)
}

fn tenfoot_shelf_at(
    state: &State,
    site: crate::domains::ui::views::detail::page::DetailSite,
    kind: ferrex_presentation::detail_page::DetailKind,
    playback: ferrex_presentation::detail_page::PlaybackFacts,
    targets: crate::domains::ui::views::detail::page::Targets,
) -> (
    Vec<DetailActionSpec>,
    Option<String>,
    crate::domains::ui::views::detail::page::Gate,
) {
    use crate::domains::ui::views::detail::page;
    use ferrex_presentation::Availability;
    use ferrex_presentation::detail_page::{
        self, DetailActionKind, DetailFacts, RecoveryKind,
    };
    let progress_unavailable = matches!(
        playback,
        detail_page::PlaybackFacts::Episodes {
            progress: detail_page::EpisodeProgress::Unavailable { .. },
            ..
        }
    );
    let facts = DetailFacts {
        kind,
        playback,
        watch: match targets.watch {
            Some(MediaID::Series(id)) => {
                page::series_watch(state, id).map(|w| w.facts)
            }
            Some(MediaID::Season(id)) => {
                page::season_watch(state, id).map(|w| w.facts)
            }
            _ => None,
        },
        save: None,
        readiness: page::readiness(state),
        policy: crate::domains::ui::playback_ui::start::RESUME_POLICY,
        mpv: false,
        recovery: vec![RecoveryKind::Back],
        sections: Vec::new(),
    };
    // The shelf's controller shows these facts; activating a slot steps it.
    let (view, gate) = page::shown(state, site, &facts);
    let note = view
        .status
        .as_ref()
        .filter(|_| progress_unavailable)
        .map(|status| status.en.clone());
    let mut specs = Vec::new();
    for (index, action) in view.actions.iter().chain(&view.recovery).enumerate()
    {
        let slot = match action.kind {
            DetailActionKind::StartOver => TenFootDetailAction::StartOver,
            DetailActionKind::RetryWatch => TenFootDetailAction::Retry,
            DetailActionKind::MarkWatched => TenFootDetailAction::MarkWatched,
            DetailActionKind::MarkUnwatched => {
                TenFootDetailAction::MarkUnwatched
            }
            DetailActionKind::Recovery {
                kind: RecoveryKind::Back,
            } => TenFootDetailAction::Back,
            _ if index == 0 => TenFootDetailAction::Primary,
            _ => continue,
        };
        let (activation, subtitle) = match &action.availability {
            Availability::Disabled { reason } => {
                (TenFootDetailActivation::Inspect, reason.en.clone())
            }
            Availability::Enabled => {
                match tenfoot_activation(action.effect, &targets) {
                    Some(activation) => (activation, String::new()),
                    None => continue,
                }
            }
        };
        specs.push(DetailActionSpec {
            action: slot,
            label: action.label.en.clone(),
            subtitle,
            activation,
            source: Some(action.kind),
        });
    }
    if let Some(item) = targets
        .item
        .filter(|item| matches!(item, MediaID::Movie(_) | MediaID::Episode(_)))
    {
        let index = specs
            .iter()
            .position(|spec| spec.action == TenFootDetailAction::Back)
            .unwrap_or(specs.len());
        specs.insert(
            index,
            DetailActionSpec {
                action: TenFootDetailAction::PlayOn,
                label: "Play on…".into(),
                subtitle: String::new(),
                activation: TenFootDetailActivation::PlayOn(item),
                source: None,
            },
        );
    }
    (specs, note, gate)
}

/// A ten-foot series or season's playback facts. With no episode the shelf
/// keeps its notice and offers no start.
fn episode_playback(
    state: &State,
    next: Option<EpisodeID>,
    first: Option<EpisodeID>,
    season: bool,
) -> ferrex_presentation::detail_page::PlaybackFacts {
    use crate::domains::ui::views::detail::page;
    use ferrex_presentation::detail_page::PlaybackFacts;
    use ferrex_presentation::play_intent::{EpisodeWatch, episode_watch};
    if next.is_none() && first.is_none() {
        return PlaybackFacts::NoPlayback;
    }
    let progress = next.map(|id| page::progress(state, MediaID::Episode(id)));
    let next_is_first = next.is_some() && next == first;
    PlaybackFacts::Episodes {
        next: progress,
        next_is_first,
        has_first: first.is_some(),
        server_resume: false,
        // D7 picks the first episode only when every episode counts as watched.
        completed: next_is_first
            && progress.is_some_and(|fact| {
                episode_watch(
                    &fact,
                    &crate::domains::ui::playback_ui::start::RESUME_POLICY,
                ) == EpisodeWatch::Completed
            }),
        // D12 waits for progress on a season; a series start asks the server.
        progress: if season {
            page::episode_progress(state)
        } else {
            ferrex_presentation::detail_page::EpisodeProgress::Ready
        },
    }
}

fn tenfoot_activation(
    effect: ferrex_presentation::detail_page::DetailEffect,
    targets: &crate::domains::ui::views::detail::page::Targets,
) -> Option<TenFootDetailActivation> {
    use ferrex_presentation::detail_page::{
        DetailEffect, PlaySubject, RecoveryKind, WatchCommand,
    };
    use ferrex_presentation::play_intent::{StartRequest, ms_from_seconds};
    match effect {
        // A series start asks the server for its next episode.
        DetailEffect::Play {
            subject: PlaySubject::Next,
            start: StartRequest::Saved | StartRequest::At { .. },
            ..
        } if targets.series.is_some() => Some(
            TenFootDetailActivation::PlaySeriesNextEpisode(targets.series?),
        ),
        DetailEffect::Play { subject, start, .. } => {
            let media = targets.subject(subject)?;
            Some(match start {
                StartRequest::FromBeginning => {
                    TenFootDetailActivation::PlayMediaFromStart(media)
                }
                StartRequest::At { seconds } => {
                    TenFootDetailActivation::PlayMediaAt(
                        media,
                        ms_from_seconds(seconds)?,
                    )
                }
                StartRequest::Saved => {
                    TenFootDetailActivation::PlayMedia(media)
                }
            })
        }
        DetailEffect::Watch {
            command: WatchCommand::MarkWatched | WatchCommand::MarkUnwatched,
        } => {
            let media = targets.watch?;
            let watched = matches!(
                effect,
                DetailEffect::Watch {
                    command: WatchCommand::MarkWatched
                }
            );
            Some(TenFootDetailActivation::BulkWatch(media, watched))
        }
        DetailEffect::Watch {
            command: WatchCommand::Reload,
        } => Some(TenFootDetailActivation::RefreshWatch),
        DetailEffect::Recover {
            kind: RecoveryKind::Back,
        } => Some(TenFootDetailActivation::Back),
        _ => None,
    }
}

/// Revalidate the drawn controller revision and concrete selected season.
fn admitted_season_activation(
    state: &State,
    data: &TenFootDetailData,
    tap: &SeasonPlaybackTap,
) -> Option<TenFootDetailActivation> {
    let (playback, spec) = data.season_playback_for_focus(&tap.focus)?;
    if tap.gate != playback.gate {
        return None;
    }
    let source = spec.source?;
    crate::domains::ui::views::detail::page::pressed(
        state,
        Some(tap.gate),
        Some(source),
    )
    .then(|| spec.activation.clone())
}

fn task_for_activation(
    activation: Option<TenFootDetailActivation>,
) -> Task<DomainMessage> {
    match activation {
        Some(TenFootDetailActivation::PlayOn(item))=>Task::done(DomainMessage::Remote(crate::remote::Message::PlayOn{item:ferrex_remote_core::wire::Item{id:item.to_uuid(),kind:ferrex_remote_core::wire::Kind::Video},from:ferrex_remote_core::wire::From::Start})),
        Some(TenFootDetailActivation::PlayMedia(media_id)) => {
            Task::done(DomainMessage::Ui(
                PlaybackMessage::PlayMediaWithId(media_id).into(),
            ))
        }
        Some(TenFootDetailActivation::PlayMediaAt(media_id, ms)) => {
            Task::done(DomainMessage::Ui(
                PlaybackMessage::PlayMediaWithIdAt(
                    media_id,
                    ferrex_presentation::play_intent::seconds_from_ms(ms)
                        as f32,
                )
                .into(),
            ))
        }
        Some(TenFootDetailActivation::PlayMediaFromStart(media_id)) => {
            Task::done(DomainMessage::Ui(
                PlaybackMessage::PlayMediaWithIdFromStart(media_id).into(),
            ))
        }
        Some(TenFootDetailActivation::RefreshWatch) => {
            Task::done(DomainMessage::Ui(
                PlaybackMessage::Ordinary(
                    crate::domains::ui::playback_ui::ordinary::Message::RefreshWatch,
                )
                .into(),
            ))
        }
        Some(TenFootDetailActivation::PlaySeriesNextEpisode(series_id)) => {
            Task::done(DomainMessage::Ui(
                PlaybackMessage::PlaySeriesNextEpisode(series_id).into(),
            ))
        }
        Some(TenFootDetailActivation::ViewSeason(series_id, season_id)) => {
            Task::done(DomainMessage::Ui(
                UiShellMessage::ViewSeason(series_id, season_id).into(),
            ))
        }
        Some(TenFootDetailActivation::ViewSeries(series_id)) => Task::done(DomainMessage::Ui(UiShellMessage::ViewTvShow(series_id).into())),
        Some(TenFootDetailActivation::ViewEpisode(episode_id)) => Task::done(
            DomainMessage::Ui(UiShellMessage::ViewEpisode(episode_id).into()),
        ),
        Some(TenFootDetailActivation::BulkWatch(media,watched))=>Task::done(DomainMessage::Ui(crate::domains::ui::bulk_watch::Message::Open(match media {
            MediaID::Series(id)=>ferrex_core::domain::watch::BulkWatchScope::Series{id:id.0},
            MediaID::Season(id)=>ferrex_core::domain::watch::BulkWatchScope::Season{id:id.0},
            _=>ferrex_core::domain::watch::BulkWatchScope::Items{ids:vec![media]},
        },watched).into())),
        Some(TenFootDetailActivation::ChooseBulkWatch(media)) => Task::done(DomainMessage::Ui(
            crate::domains::ui::bulk_watch::Message::Choose(media).into())),
        Some(TenFootDetailActivation::Save(media)) => Task::done(DomainMessage::Ui(
            crate::domains::ui::collection_save::CollectionSaveMessage::Open(media).into(),
        )),
        Some(TenFootDetailActivation::Back) => {
            Task::done(DomainMessage::Ui(UiShellMessage::NavigateBack.into()))
        }
        None | Some(TenFootDetailActivation::Inspect) => Task::none(),
    }
}

#[derive(Debug, Clone, Copy)]
pub struct TenFootWatchInfo {
    pub has_watch_state: bool,
    pub in_progress: bool,
    /// The item's saved progress, for the shared rule and its copy.
    pub progress: ferrex_presentation::play_intent::ProgressFact,
}

impl Default for TenFootWatchInfo {
    fn default() -> Self {
        Self {
            has_watch_state: false,
            in_progress: false,
            progress: ferrex_presentation::play_intent::ProgressFact::Absent,
        }
    }
}

impl TenFootWatchInfo {
    /// Rust-owned progress copy (D5): where Play resumes, or Watched.
    fn progress_label(self) -> Option<String> {
        ferrex_presentation::play_intent::progress_label(
            &self.progress,
            &crate::domains::ui::playback_ui::start::RESUME_POLICY,
        )
        .map(|copy| copy.en)
    }
}

fn watch_info_for_media(state: &State, media_id: &MediaID) -> TenFootWatchInfo {
    let watch = state.domains.media.state.user_watch_state.as_ref();
    let Some(watch_state) = watch else {
        return TenFootWatchInfo::default();
    };
    // The shared start rule (D2, D9, D16): Resume exactly when Play resumes.
    let progress =
        crate::domains::ui::playback_ui::start::progress_fact(watch, *media_id);
    TenFootWatchInfo {
        has_watch_state: watch_state
            .get_by_media_id(media_id.as_uuid())
            .is_some()
            || watch_state.completed.contains(media_id.as_uuid()),
        in_progress: matches!(
            ferrex_presentation::play_intent::start_choice(
                &progress,
                &crate::domains::ui::playback_ui::start::RESUME_POLICY,
            ),
            ferrex_presentation::play_intent::StartChoice::Resume { .. }
        ),
        progress,
    }
}

fn detail_media(state: &State) -> Option<MediaID> {
    use crate::domains::ui::types::ViewState;
    match state.domains.ui.state.view {
        ViewState::MovieDetail { movie_id, .. } => {
            Some(MediaID::Movie(movie_id))
        }
        ViewState::SeriesDetail { series_id, .. } => {
            Some(MediaID::Series(series_id))
        }
        ViewState::SeasonDetail { season_id, .. } => {
            Some(MediaID::Season(season_id))
        }
        ViewState::EpisodeDetail { episode_id, .. } => {
            Some(MediaID::Episode(episode_id))
        }
        _ => None,
    }
}

fn optional_fact(label: &str, value: Option<&str>) -> Option<DetailFact> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(|value| DetailFact::neutral(label, value))
}
fn facts_section(facts: Vec<Option<DetailFact>>) -> Vec<DetailSection> {
    let facts: Vec<_> = facts.into_iter().flatten().collect();
    if facts.is_empty() {
        Vec::new()
    } else {
        vec![DetailSection::Facts(DetailFactPanel {
            title: "Details".into(),
            facts,
        })]
    }
}
fn names<'a>(values: impl Iterator<Item = &'a str>) -> String {
    values
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .collect::<Vec<_>>()
        .join(", ")
}
fn movie_sections(
    movie: &ferrex_core::player_prelude::MovieReference,
) -> Vec<DetailSection> {
    let details = &movie.details;
    let genres = names(details.genres.iter().map(|genre| genre.name.as_str()));
    let production = names(
        details
            .production_companies
            .iter()
            .map(|company| company.name.as_str()),
    );
    let directors = names(
        details
            .crew
            .iter()
            .filter(|crew| crew.job == "Director")
            .map(|crew| crew.name.as_str()),
    );
    let mut sections = facts_section(vec![
        optional_fact("Release date", details.release_date.as_deref()),
        optional_fact("Genres", Some(&genres)),
        optional_fact("Production", Some(&production)),
        optional_fact("Status", details.status.as_deref()),
        optional_fact("Director", Some(&directors)),
    ]);
    sections.extend(technical_section(
        movie.file.media_file_metadata.as_ref(),
        Some(movie.file.size),
    ));
    sections
}
fn series_sections(
    details: &ferrex_model::EnhancedSeriesDetails,
) -> Vec<DetailSection> {
    let genres = names(details.genres.iter().map(|genre| genre.name.as_str()));
    let production = names(
        details
            .production_companies
            .iter()
            .map(|company| company.name.as_str()),
    );
    let networks =
        names(details.networks.iter().map(|network| network.name.as_str()));
    facts_section(vec![
        optional_fact("First aired", details.first_air_date.as_deref()),
        optional_fact("Last aired", details.last_air_date.as_deref()),
        optional_fact("Genres", Some(&genres)),
        optional_fact("Networks", Some(&networks)),
        optional_fact("Production", Some(&production)),
        optional_fact("Status", details.status.as_deref()),
        optional_fact("Content rating", details.content_rating.as_deref()),
    ])
}
fn episode_sections(
    episode: &ferrex_core::player_prelude::EpisodeReference,
) -> Vec<DetailSection> {
    let mut sections = facts_section(vec![
        optional_fact("Air date", episode.details.air_date.as_deref()),
        optional_fact(
            "Production code",
            episode.details.production_code.as_deref(),
        ),
    ]);
    sections.extend(technical_section(
        episode.file.media_file_metadata.as_ref(),
        Some(episode.file.size),
    ));
    sections
}
fn technical_section(
    metadata: Option<&ferrex_model::files::MediaFileMetadata>,
    file_size: Option<u64>,
) -> Option<DetailSection> {
    let metadata = metadata?;
    let mut facts = Vec::new();
    if let Some((width, height)) = metadata.width.zip(metadata.height) {
        facts.push(DetailFact::neutral(
            "Resolution",
            format!("{width}×{height}"),
        ));
    }
    facts.extend(optional_fact("Video", metadata.video_codec.as_deref()));
    facts.extend(optional_fact("Audio", metadata.audio_codec.as_deref()));
    if let Some(bitrate) = metadata.bitrate {
        facts.push(DetailFact::neutral(
            "Bitrate",
            format!("{:.1} Mbps", bitrate as f64 / 1_000_000.0),
        ));
    }
    if let Some(rate) = metadata.framerate.filter(|value| value.is_finite()) {
        facts.push(DetailFact::neutral("Frame rate", format!("{rate:.2} fps")));
    }
    if let Some(size) = file_size {
        facts.push(DetailFact::neutral(
            "Size",
            format!("{:.2} GB", size as f64 / (1024.0 * 1024.0 * 1024.0)),
        ));
    }
    let hdr = metadata.color_transfer.as_ref().and_then(|transfer| {
        let transfer = transfer.to_ascii_lowercase();
        if transfer.contains("2084") {
            Some("HDR10")
        } else if transfer.contains("hlg") {
            Some("HLG")
        } else {
            None
        }
    });
    if let Some(hdr) = hdr {
        let value = metadata
            .bit_depth
            .map_or_else(|| hdr.to_owned(), |bits| format!("{hdr} {bits}bit"));
        facts.push(DetailFact {
            label: "HDR".into(),
            value,
            tone: DetailTone::Accent,
        });
    } else if let Some(bits) = metadata.bit_depth {
        facts.push(DetailFact::neutral("Bit depth", format!("{bits} bit")));
    }
    if facts.is_empty() {
        None
    } else {
        // The existing flat fact surface keeps all technical fields reachable
        // vertically; its horizontal-only ribbon has no remote focus targets.
        Some(DetailSection::Facts(DetailFactPanel {
            title: "Technical details".into(),
            facts,
        }))
    }
}

fn credit_panels(
    media: MediaID,
    cast: &[ferrex_model::details::CastMember],
    crew: &[ferrex_model::details::CrewMember],
    guests: &[ferrex_model::details::CastMember],
) -> Vec<TenFootDetailPanel> {
    let mut panels = Vec::new();
    for (kind, members) in
        [(CreditKind::Cast, cast), (CreditKind::GuestCast, guests)]
    {
        if members.is_empty() {
            continue;
        }
        let mut occurrences = HashMap::<String, usize>::new();
        let items = members
            .iter()
            .map(|member| {
                let base = member.credit_id.clone().unwrap_or_else(|| {
                    format!("{}:{}", member.id, member.character)
                });
                let occurrence = occurrences.entry(base.clone()).or_default();
                let id = format!("{base}:{}", *occurrence);
                *occurrence += 1;
                credit_item(
                    id,
                    if member.name.trim().is_empty() {
                        "Unknown cast member"
                    } else {
                        &member.name
                    },
                    &member.character,
                    member.image_id,
                    member
                        .person_id
                        .unwrap_or_else(|| Uuid::from_u128(member.id as u128)),
                )
            })
            .collect();
        panels.push(TenFootDetailPanel {
            season_playback: None,
            id: TenFootDetailPanelId::Credits(media, kind),
            empty_message: String::new(),
            items,
        });
    }
    if !crew.is_empty() {
        let mut occurrences = HashMap::<String, usize>::new();
        let items = crew
            .iter()
            .map(|member| {
                let base = member
                    .credit_id
                    .clone()
                    .unwrap_or_else(|| format!("{}:{}", member.id, member.job));
                let occurrence = occurrences.entry(base.clone()).or_default();
                let id = format!("{base}:{}", *occurrence);
                *occurrence += 1;
                credit_item(
                    id,
                    if member.name.trim().is_empty() {
                        "Unknown crew member"
                    } else {
                        &member.name
                    },
                    &member.job,
                    member.profile_iid,
                    member
                        .person_id
                        .unwrap_or_else(|| Uuid::from_u128(member.id as u128)),
                )
            })
            .collect();
        panels.push(TenFootDetailPanel {
            season_playback: None,
            id: TenFootDetailPanelId::Credits(media, CreditKind::Crew),
            empty_message: String::new(),
            items,
        });
    }
    panels
}
fn credit_item(
    id: String,
    name: &str,
    role: &str,
    image_id: Option<Uuid>,
    person: Uuid,
) -> TenFootDetailPanelItem {
    let mut rail_item = DetailMediaRailItem::new(
        id.clone(),
        name,
        DetailArtwork::Profile {
            media_uuid: image_id.unwrap_or(person),
            image_id,
            alt: format!("{name} profile"),
        },
    );
    if !role.trim().is_empty() {
        rail_item = rail_item.with_meta(role);
    }
    TenFootDetailPanelItem {
        id: TenFootDetailItemId::Credit(id),
        activation: TenFootDetailActivation::Inspect,
        rail_item,
    }
}

fn season_panel_item(
    season: &ferrex_core::player_prelude::SeasonReference,
    poster_request_size: ImageSize,
) -> TenFootDetailPanelItem {
    let number = season.season_number.value();
    let title = if number == 0 {
        "Specials".to_string()
    } else if season.details.name.is_empty() {
        format!("Season {number}")
    } else {
        season.details.name.clone()
    };
    let subtitle = if number == 0 {
        "Specials".to_string()
    } else {
        format!("Season {number}")
    };
    let context = plural_label(
        season.details.episode_count as usize,
        "episode",
        "episodes",
    );
    let id = TenFootDetailItemId::Season(season.id);
    let artwork = DetailArtwork::tv_poster(
        season.id.to_uuid(),
        season.details.primary_poster_iid,
        format!("{title} poster"),
    )
    .with_request_size(poster_request_size);
    let rail_item = DetailMediaRailItem::new(id.stable_id(), title, artwork)
        .with_meta(subtitle)
        .with_badge(context);

    TenFootDetailPanelItem {
        id,
        activation: TenFootDetailActivation::ViewSeason(
            season.series_id,
            season.id,
        ),
        rail_item,
    }
}

fn episode_panel_item_with_watch(
    state: &State,
    episode: &ferrex_core::player_prelude::EpisodeReference,
) -> TenFootDetailPanelItem {
    let mut item = episode_panel_item(episode);
    let fact = crate::domains::ui::views::detail::page::progress(
        state,
        MediaID::Episode(episode.id),
    );
    if let ferrex_presentation::play_intent::ProgressFact::Recorded { row } =
        fact
    {
        let watched = ferrex_presentation::play_intent::counts_as_watched(
            &row,
            &ferrex_presentation::play_intent::ResumePolicy::SERVER_DEFAULT,
        );
        let badge_watched =
            crate::domains::ui::views::detail::page::verified_watch_item(
                state,
                MediaID::Episode(episode.id),
            )
            .map(|item| item.watched)
            .unwrap_or(watched);
        item.rail_item.badge = ferrex_presentation::watch_actions::watch_badge(
            u32::from(badge_watched),
            1,
            u32::from(!watched && row.position_ms > 0),
        );
        item.rail_item.progress = row
            .duration_ms
            .filter(|duration| *duration > 0)
            .map(|duration| {
                (row.position_ms as f32 / duration as f32).clamp(0.0, 1.0)
            });
    } else {
        item.rail_item.badge =
            crate::domains::ui::views::detail::page::verified_watch_item(
                state,
                MediaID::Episode(episode.id),
            )
            .and_then(|item| {
                ferrex_presentation::watch_actions::watch_badge(
                    u32::from(item.watched),
                    1,
                    0,
                )
            });
    }
    item
}

fn episode_panel_item(
    episode: &ferrex_core::player_prelude::EpisodeReference,
) -> TenFootDetailPanelItem {
    let title = if episode.details.name.is_empty() {
        format!("Episode {}", episode.episode_number.value())
    } else {
        episode.details.name.clone()
    };
    let subtitle = format!(
        "S{:02}E{:02}",
        episode.season_number.value(),
        episode.episode_number.value()
    );
    let context = episode
        .details
        .runtime
        .map(|runtime| format!("{runtime} min • Open details"))
        .unwrap_or_else(|| "Open details".to_string());
    let id = TenFootDetailItemId::Episode(episode.id);
    let artwork = DetailArtwork::still(
        episode.id.to_uuid(),
        episode.details.primary_still_iid,
        format!("{title} still"),
    );
    let rail_item = DetailMediaRailItem::new(id.stable_id(), title, artwork)
        .with_meta(subtitle)
        .with_badge(context);

    TenFootDetailPanelItem {
        id,
        activation: TenFootDetailActivation::ViewEpisode(episode.id),
        rail_item,
    }
}

fn season_title(
    season: &ferrex_core::player_prelude::SeasonReference,
) -> String {
    season_number_title(season.season_number.value())
}

fn season_number_title(number: u16) -> String {
    if number == 0 {
        "Specials".to_string()
    } else {
        format!("Season {number}")
    }
}

fn runtime_label(minutes: u32) -> String {
    let hours = minutes / 60;
    let mins = minutes % 60;
    if hours > 0 {
        format!("{}h {}m", hours, mins)
    } else {
        format!("{}m", mins)
    }
}

fn duration_label(seconds: f64) -> String {
    let total_minutes = (seconds / 60.0).round().max(0.0) as u32;
    runtime_label(total_minutes)
}

fn plural_label(count: usize, singular: &str, plural: &str) -> String {
    if count == 1 {
        format!("1 {singular}")
    } else {
        format!("{count} {plural}")
    }
}

fn before_after_copy(start: usize, end: usize, total: usize) -> String {
    match (start > 0, end < total) {
        (true, true) => format!("{} before • {} after", start, total - end),
        (true, false) => format!("{} before", start),
        (false, true) => format!("{} after", total - end),
        (false, false) => "All visible".to_string(),
    }
}

fn visible_panel_columns_for_metrics(
    width: f32,
    plan: &DetailLayoutPlan,
    metrics: DetailRailMetrics,
) -> usize {
    let mut available = (width - plan.page_padding_x * 2.0)
        .max(1.0)
        .min(plan.content_width);
    if metrics.variant == DetailRailCardVariant::Profile {
        available = (available
            - 2.0 * (panel_band_padding(plan) + panel_body_padding(plan)))
        .max(1.0);
    }
    let card_width = metrics.card_width.max(1.0);
    let gap = metrics.gap.max(0.0);
    ((available + gap) / (card_width + gap)).floor().max(1.0) as usize
}

pub fn visible_panel_columns_for_width(
    width: f32,
    plan: &DetailLayoutPlan,
) -> usize {
    visible_panel_columns_for_metrics(
        width,
        plan,
        plan.rail.metrics_for(DetailRailCardVariant::StillWide),
    )
}

pub fn bounded_panel_window_start(
    current_start: usize,
    focused_index: Option<usize>,
    total: usize,
    columns: usize,
    rows: usize,
) -> usize {
    if total == 0 {
        return 0;
    }

    let columns = columns.max(1);
    let rows = rows.max(1);
    let visible_count = (columns * rows).min(total).max(1);
    let max_start = total.saturating_sub(visible_count);
    let mut start = current_start.min(max_start);
    start = (start / columns) * columns;

    if let Some(index) = focused_index.map(|idx| idx.min(total - 1)) {
        if index < start {
            start = (index / columns) * columns;
        } else if index >= start + visible_count {
            let focus_row = index / columns;
            start = focus_row.saturating_add(1).saturating_sub(rows) * columns;
        }
    }

    start.min(max_start)
}

pub fn bounded_two_row_window_start(
    current_start: usize,
    focused_index: Option<usize>,
    total: usize,
    columns: usize,
) -> usize {
    bounded_panel_window_start(
        current_start,
        focused_index,
        total,
        columns,
        TWO_ROW_PANEL_ROWS,
    )
}

fn tenfoot_surface_style(
    tokens: DetailForegroundSurfaceTokens,
) -> impl Fn(&Theme) -> container::Style + Clone {
    move |_| container::Style {
        text_color: Some(tokens.text),
        background: Some(Background::Color(tokens.background)),
        border: Border {
            color: tokens.edge,
            width: tokens.border_width,
            radius: tokens.radius.into(),
        },
        shadow: if tokens.shadow_blur > 0.0 {
            Shadow {
                color: Color::from_rgba(0.0, 0.0, 0.0, 0.28),
                offset: Vector::new(0.0, tokens.shadow_blur * 0.10),
                blur_radius: tokens.shadow_blur,
            }
        } else {
            Shadow::default()
        },
        snap: false,
    }
}

fn action_tone(action: TenFootDetailAction) -> DetailTone {
    match action {
        TenFootDetailAction::Primary => DetailTone::Accent,
        TenFootDetailAction::StartOver | TenFootDetailAction::PlayOn => {
            DetailTone::Neutral
        }
        TenFootDetailAction::Retry => DetailTone::Neutral,
        TenFootDetailAction::Save
        | TenFootDetailAction::MarkWatched
        | TenFootDetailAction::MarkUnwatched => DetailTone::Neutral,
        TenFootDetailAction::Series
        | TenFootDetailAction::Season
        | TenFootDetailAction::PlaySeason => DetailTone::Neutral,
        TenFootDetailAction::Back => DetailTone::Muted,
    }
}

fn tone_accent_color(tone: DetailTone) -> Color {
    match tone {
        DetailTone::Accent => theme::MediaServerTheme::ACCENT,
        DetailTone::Success => theme::MediaServerTheme::SUCCESS,
        DetailTone::Warning => theme::MediaServerTheme::WARNING,
        DetailTone::Danger => theme::MediaServerTheme::ERROR,
        DetailTone::Neutral | DetailTone::Muted => Color::from_rgba(
            theme::MediaServerTheme::TEXT_PRIMARY.r,
            theme::MediaServerTheme::TEXT_PRIMARY.g,
            theme::MediaServerTheme::TEXT_PRIMARY.b,
            0.88,
        ),
    }
}

fn tenfoot_focus_fill(accent: Color) -> Color {
    Color::from_rgba(
        (0.055 + accent.r * 0.18).min(1.0),
        (0.045 + accent.g * 0.12).min(1.0),
        (0.070 + accent.b * 0.18).min(1.0),
        0.97,
    )
}

fn tenfoot_button_style(
    tokens: DetailForegroundSurfaceTokens,
    tone: DetailTone,
    focused: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style + Clone {
    move |_, status| {
        let hovered =
            matches!(status, button::Status::Hovered | button::Status::Pressed);
        let accent = tone_accent_color(tone);
        let background = if focused {
            tenfoot_focus_fill(accent)
        } else if tone == DetailTone::Accent {
            Color::from_rgba(accent.r, accent.g, accent.b, 0.80)
        } else if hovered {
            Color::from_rgba(1.0, 1.0, 1.0, 0.13 + tokens.intensity * 0.07)
        } else {
            Color::from_rgba(1.0, 1.0, 1.0, 0.05 + tokens.intensity * 0.05)
        };
        let border_color = if focused {
            theme::MediaServerTheme::ACCENT
        } else if tone == DetailTone::Accent {
            Color::from_rgba(accent.r, accent.g, accent.b, 0.88)
        } else if hovered {
            Color::from_rgba(1.0, 1.0, 1.0, 0.38)
        } else {
            Color::from_rgba(1.0, 1.0, 1.0, 0.12)
        };

        button::Style {
            text_color: theme::MediaServerTheme::TEXT_PRIMARY,
            background: Some(Background::Color(background)),
            border: Border {
                color: border_color,
                width: if focused { 4.0 } else { 1.0 },
                radius: tokens.radius.max(2.0).into(),
            },
            shadow: if focused {
                Shadow {
                    color: Color::from_rgba(0.0, 0.0, 0.0, 0.72),
                    offset: Vector::new(0.0, 0.0),
                    blur_radius: 34.0,
                }
            } else if hovered {
                Shadow {
                    color: Color::from_rgba(0.0, 0.0, 0.0, 0.34),
                    offset: Vector::new(0.0, 4.0),
                    blur_radius: 18.0,
                }
            } else {
                Shadow::default()
            },
            snap: false,
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::infra::{
        constants::layout::{calculations::ScaledLayout, grid},
        design_tokens::{ScalingContext, SizeProvider},
    };

    fn layout_plan(width: f32, height: f32, scale: f32) -> DetailLayoutPlan {
        let sizes =
            SizeProvider::new(ScalingContext::new().with_user_scale(scale));
        let layout = ScaledLayout::new(sizes.scale, grid::EFFECTIVE_SPACING);
        crate::domains::ui::views::detail::solve_detail_layout(
            DetailLayoutInput::from_runtime(
                width,
                height,
                sizes
                    .scale(72.0)
                    .max(sizes.scale_font(24.0) + sizes.scale(32.0)),
                DetailInterfaceMode::TenFoot,
                &sizes,
                &layout,
            ),
        )
    }

    fn detail_reading_state() -> State {
        let mut state = State::new("http://127.0.0.1:9".into());
        state.interface_mode = crate::state::InterfaceMode::TenFoot;
        state.is_authenticated = true;
        state.window_size = iced::Size::new(960.0, 540.0);
        state.domains.ui.state.size_provider =
            SizeProvider::new(ScalingContext::new().with_user_scale(3.0));
        state.domains.ui.state.scaled_layout =
            ScaledLayout::new(3.0, grid::EFFECTIVE_SPACING);
        crate::infra::service_registry::init_registry(
            state.image_service.clone(),
        );
        state
    }

    #[tokio::test]
    async fn d6_detail_composition_episode_title_keeps_words_and_normal_hero() {
        let mut state = detail_reading_state();
        state.domains.ui.state.view =
            crate::domains::ui::types::ViewState::EpisodeDetail {
                episode_id: episode_id(2),
            };
        let mut data = detail_data(&[]);
        data.eyebrow = "Episode Details".into();
        data.title = "Mentally Divergent".into();
        data.image = DetailImage::Still {
            media_uuid: episode_id(2).to_uuid(),
            iid: None,
        };
        let action = TenFootDetailFocusId::Action(TenFootDetailAction::Primary);
        for (width, height, scale) in
            [(960.0, 540.0, 3.0), (1920.0, 1080.0, 1.0)]
        {
            state.window_size = iced::Size::new(width, height);
            state.domains.ui.state.size_provider =
                SizeProvider::new(ScalingContext::new().with_user_scale(scale));
            state.domains.ui.state.scaled_layout =
                ScaledLayout::new(scale, grid::EFFECTIVE_SPACING);
            let plan = tenfoot_detail_layout_plan(&state);
            let sizes = &state.domains.ui.state.size_provider;
            let original = solve_detail_layout_with_sizes(
                DetailLayoutInput::from_runtime(
                    width,
                    height,
                    super::super::header_height(&state),
                    DetailInterfaceMode::TenFoot,
                    sizes,
                    &state.domains.ui.state.scaled_layout,
                )
                .with_hero_art_aspect(DetailArtAspect::Still),
                sizes,
            );
            assert_eq!(
                plan.typography.hero_title.size,
                original.typography.hero_title.size,
                "composition must not shrink the resolved title font"
            );
            let mut native = iced_test::Simulator::with_size(
                iced::Settings::default(),
                iced::Size::new(plan.content_width, 8192.0),
                view_hero(&state, &data, Some(&action), &plan),
            );
            let title = native
                .find(iced::widget::Id::new("tenfoot-detail-title"))
                .unwrap()
                .bounds();
            let line_height = plan.typography.hero_title.line_height_px();
            let inner = plan.content_width - 2.0 * hero_padding(&plan);
            if scale == 3.0 {
                assert!(
                    (title.width - inner).abs() < 0.1,
                    "the actual episode title must receive the padded full width: {title:?}, {inner}"
                );
                assert!(
                    title.height <= line_height * 2.0 + 0.1,
                    "Mentally/Divergent must fit two native word lines rather than five glyph fragments: {title:?}"
                );
                assert!(title.height <= title_page_height(&plan) + 0.1);
            } else {
                let (image_width, _) = hero_image_size(&data.image, &plan);
                assert!(
                    title.x >= hero_padding(&plan) + image_width
                        && title.width < inner,
                    "normal1080p keeps artwork and copy side by side: {title:?}"
                );
                assert!(title.height <= line_height + 0.1);
            }
        }
    }

    #[tokio::test]
    async fn d6_detail_composition_normal_nested_captions_use_native_row_height()
     {
        let mut state = detail_reading_state();
        state.window_size = iced::Size::new(1920.0, 1080.0);
        state.domains.ui.state.size_provider =
            SizeProvider::new(ScalingContext::new().with_user_scale(1.0));
        state.domains.ui.state.scaled_layout =
            ScaledLayout::new(1.0, grid::EFFECTIVE_SPACING);
        let plan = tenfoot_detail_layout_plan(&state);
        for mut panel in [
            TenFootDetailPanel {
                season_playback: None,
                id: TenFootDetailPanelId::SeriesSeasons(SeriesID(
                    Uuid::from_u128(5),
                )),
                empty_message: String::new(),
                items: vec![season_item(1), season_item(2)],
            },
            TenFootDetailPanel {
                season_playback: None,
                id: TenFootDetailPanelId::SeasonEpisodes(season_id(1)),
                empty_message: String::new(),
                items: (0..13).map(episode_item).collect(),
            },
        ] {
            let is_season =
                matches!(panel.id, TenFootDetailPanelId::SeriesSeasons(_));
            let index = if is_season { 0 } else { 6 };
            let title = if is_season {
                "Season 1"
            } else {
                "Mentally Divergent"
            };
            let meta = if is_season {
                "Season 1 • 13 episodes"
            } else {
                "S01E02 • 43 min • Open details"
            };
            panel.items[index].rail_item.title = title.into();
            panel.items[index].rail_item.meta = Some(meta.into());
            panel.items[index].rail_item.badge = None;
            let long_title = "Another episode whose supplied title needs readable wrapped lines";
            if !is_season {
                panel.items[0].rail_item.title = long_title.into();
            }
            assert!(
                !panel_needs_compact_cards(&panel, &plan),
                "normal native captions must not trigger the short-view art geometry"
            );
            let metrics = panel_metrics_for_panel(&panel, &plan);
            let columns = visible_panel_columns_for_metrics(
                state.window_size.width,
                &plan,
                metrics,
            );
            let rows = panel_rows_for_metrics(metrics);
            if is_season {
                assert!(metrics.art_height > 300.0);
            } else {
                let original =
                    plan.rail.metrics_for(DetailRailCardVariant::StillWide);
                assert_eq!(
                    (metrics.art_width, metrics.art_height),
                    (original.art_width, original.art_height)
                );
                assert_eq!(rows, 2);
                assert!(index >= columns, "exercise a nonfirst caption row");
            }
            let focus = TenFootDetailFocusId::PanelItem {
                panel: panel.id.clone(),
                item: panel.items[index].id(),
            };
            let mut data = detail_data(&[]);
            data.panels = vec![panel.clone()];
            let mut detail = TenFootDetailState::new();
            detail.follow_focus_window(&data, &focus, columns, rows);
            let content = container(view_panel(
                &state,
                &detail,
                &panel,
                Some(&focus),
                &plan,
                None,
            ))
            .id(iced::widget::Id::new("d6-normal-native-panel"));
            let mut native = iced_test::Simulator::with_size(
                iced::Settings::default(),
                iced::Size::new(plan.content_width, 8192.0),
                content,
            );
            let label = native.find(title).unwrap().bounds();
            let metadata = native.find(meta).unwrap().bounds();
            let caption = native
                .find(iced::widget::Id::from(format!(
                    "tenfoot-detail-caption:{focus:?}"
                )))
                .unwrap()
                .bounds();
            let target = native.find(focus_reveal_id(&focus)).unwrap().bounds();
            let band = native
                .find(iced::widget::Id::new("d6-normal-native-panel"))
                .unwrap()
                .bounds();
            assert!(
                label.height >= 22.0 && metadata.height >= 20.0,
                "actual native text needs couch-sized bounds: {label:?}, {metadata:?}"
            );
            assert!(metadata.y >= label.y + label.height);
            assert!(caption.y >= target.y + metrics.art_height);
            assert!(
                metadata.y + metadata.height
                    <= caption.y + caption.height + 0.1
            );
            assert!(
                caption.y + caption.height <= target.y + target.height + 0.1
            );
            assert!(
                target.y + target.height <= band.y + band.height + 0.1,
                "the observed band must include the full caption row: {target:?}, {band:?}"
            );
            if !is_season {
                let wrapped = native.find(long_title).unwrap().bounds();
                assert!(
                    wrapped.height
                        > plan.typography.rail_title.line_height_px()
                );
                assert!(wrapped.y + wrapped.height <= band.y + band.height);
            }
        }
    }

    #[tokio::test]
    async fn d6_constrained_rail_heading_reads_each_native_part_and_returns_to_same_card()
     {
        let state = detail_reading_state();
        let plan = tenfoot_detail_layout_plan(&state);
        for id in [
            TenFootDetailPanelId::Credits(
                MediaID::Movie(MovieID(Uuid::from_u128(7))),
                CreditKind::Cast,
            ),
            TenFootDetailPanelId::Credits(
                MediaID::Movie(MovieID(Uuid::from_u128(7))),
                CreditKind::GuestCast,
            ),
            TenFootDetailPanelId::SeriesSeasons(SeriesID(Uuid::from_u128(5))),
            TenFootDetailPanelId::SeasonEpisodes(season_id(1)),
        ] {
            let mut data = detail_data(&[80]);
            data.panels[0].id = id.clone();
            assert!(panel_needs_heading_reading(&data.panels[0], &plan));
            data.heading_reading_panels.insert(id.clone());
            let opener =
                data.focus_for_panel_index(&data.panels[0], 11).unwrap();
            let metrics = panel_metrics_for_panel(&data.panels[0], &plan);
            let columns = visible_panel_columns_for_metrics(
                state.window_size.width,
                &plan,
                metrics,
            );
            let rows = panel_rows_for_metrics(metrics);
            let mut detail = TenFootDetailState::new();
            detail.follow_focus_window(&data, &opener, columns, rows);
            let retained_window =
                detail.panel_window_start(&id, 80, columns, rows);
            let mut current = data
                .move_focus(Some(&opener), SpatialDirection::Up, columns, rows)
                .unwrap();
            for part in [
                PanelHeadingPart::Status,
                PanelHeadingPart::Range,
                PanelHeadingPart::Title,
            ] {
                assert!(
                    matches!(&current, TenFootDetailFocusId::PanelHeading { part: actual, .. } if *actual == part)
                );
                assert!(
                    data.activation_for_focus(&current).is_none(),
                    "headings must never activate their retained card"
                );
                detail.follow_focus_window(&data, &current, columns, rows);
                assert_eq!(
                    detail.panel_window_start(&id, 80, columns, rows),
                    retained_window
                );
                let mut native = iced_test::Simulator::with_size(
                    iced::Settings::default(),
                    iced::Size::new(plan.content_width, 8192.0),
                    view_panel(
                        &state,
                        &detail,
                        &data.panels[0],
                        Some(&current),
                        &plan,
                        None,
                    ),
                );
                let target =
                    native.find(focus_reveal_id(&current)).unwrap().bounds();
                let end = (retained_window + columns * rows).min(80);
                let copy = match part {
                    PanelHeadingPart::Title => id.title().to_owned(),
                    PanelHeadingPart::Range => {
                        format!("{}–{} of 80", retained_window + 1, end)
                    }
                    PanelHeadingPart::Status => {
                        before_after_copy(retained_window, end, 80)
                    }
                    PanelHeadingPart::Watch => "Watch season…".into(),
                    PanelHeadingPart::Playback(_) => unreachable!(
                        "this fixture has no season playback controls"
                    ),
                };
                let label = native.find(copy.as_str()).unwrap().bounds();
                assert!(
                    target.height <= plan.available_height
                        && target.width <= plan.content_width,
                    "each native heading/pill needs a complete reveal target: {part:?}, {target:?}"
                );
                assert!(
                    label.x >= target.x
                        && label.y >= target.y
                        && label.x + label.width
                            <= target.x + target.width + 0.1
                        && label.y + label.height
                            <= target.y + target.height + 0.1,
                    "the entire native copy belongs inside its reading frame: {copy:?}, {label:?}, {target:?}"
                );
                drop(native);
                if part != PanelHeadingPart::Title {
                    current = data
                        .move_focus(
                            Some(&current),
                            SpatialDirection::Up,
                            columns,
                            rows,
                        )
                        .unwrap();
                }
            }
            for _ in 0..3 {
                current = data
                    .move_focus(
                        Some(&current),
                        SpatialDirection::Down,
                        columns,
                        rows,
                    )
                    .unwrap();
            }
            assert_eq!(
                current, opener,
                "reading restores the original nonzero card occurrence"
            );
            detail.focus_id = data.move_focus(
                Some(&opener),
                SpatialDirection::Up,
                columns,
                rows,
            );
            data.heading_reading_panels.clear();
            assert_eq!(
                detail.resolved_focus(&data),
                Some(opener),
                "a reflow that no longer needs a reading stop retains its card"
            );
        }
    }

    #[test]
    fn d6_rail_heading_entry_keeps_same_panel_rows_and_reads_next_panel() {
        let mut data = detail_data(&[4, 4]);
        data.heading_reading_panels =
            data.panels.iter().map(|panel| panel.id.clone()).collect();
        let first = panel_focus(&data, 0, 0);
        let next_row = panel_focus(&data, 0, 2);
        assert_eq!(
            data.move_focus(Some(&first), SpatialDirection::Down, 2, 2),
            Some(next_row.clone()),
            "same-panel vertical movement remains attached to the next card row"
        );
        let next_panel = data
            .move_focus(Some(&next_row), SpatialDirection::Down, 2, 2)
            .unwrap();
        assert!(
            matches!(&next_panel, TenFootDetailFocusId::PanelHeading { panel, item, part: PanelHeadingPart::Title }
            if *panel == data.panels[1].id && *item == data.panels[1].items[0].id()),
            "cross-panel entry reads the next heading before its retained card"
        );
        let mut current = next_panel;
        for _ in 0..3 {
            current = data
                .move_focus(Some(&current), SpatialDirection::Down, 2, 2)
                .unwrap();
        }
        assert_eq!(current, panel_focus(&data, 1, 0));
        let mut status = data
            .move_focus(Some(&current), SpatialDirection::Up, 2, 2)
            .unwrap();
        for _ in 0..3 {
            status = data
                .move_focus(Some(&status), SpatialDirection::Up, 2, 2)
                .unwrap();
        }
        assert_eq!(
            status, next_row,
            "reading back above the next header retains the preceding row target"
        );
    }

    #[tokio::test]
    async fn d6_constrained_facts_keep_labels_and_values_readable_in_native_rows()
     {
        let mut state = detail_reading_state();
        let plan = tenfoot_detail_layout_plan(&state);
        let sizes = &state.domains.ui.state.size_provider;
        let sections = facts_section(vec![
            Some(DetailFact::neutral(
                "Production",
                "Disney Television Animation, DisneyToon Studios",
            )),
            Some(DetailFact::neutral("Air date", "2015-01-22")),
        ]);
        let mut native = iced_test::Simulator::with_size(
            iced::Settings::default(),
            iced::Size::new(plan.content_width, 8192.0),
            view_stage_sections(&sections, &plan, sizes, &[]),
        );
        let production = native.find("Production").unwrap().bounds();
        let studios = native
            .find("Disney Television Animation, DisneyToon Studios")
            .unwrap()
            .bounds();
        let air_date = native.find("Air date").unwrap().bounds();
        let date = native.find("2015-01-22").unwrap().bounds();
        assert!(
            production.height
                <= plan.typography.fact_label.line_height_px() + 0.1,
            "Production must remain a complete native line: {production:?}"
        );
        assert!(
            (production.x - studios.x).abs() < 0.1
                && studios.y >= production.y + production.height,
            "the value belongs below its full-width label: {production:?}, {studios:?}"
        );
        assert!(
            studios.width > plan.content_width * 0.8
                && studios.height
                    <= plan.typography.fact_value.line_height_px() * 4.0 + 0.1,
            "the actual shared renderer must use native phrase-width lines: {studios:?}"
        );
        assert!(
            date.height <= plan.typography.fact_value.line_height_px() + 0.1
                && (air_date.x - date.x).abs() < 0.1
                && date.y >= air_date.y + air_date.height,
            "the air date must not split into a final digit on another row: {air_date:?}, {date:?}"
        );
        drop(native);

        // The established normal couch composition keeps its existing rows.
        state.window_size = iced::Size::new(1920.0, 1080.0);
        state.domains.ui.state.size_provider =
            SizeProvider::new(ScalingContext::new().with_user_scale(1.0));
        state.domains.ui.state.scaled_layout =
            ScaledLayout::new(1.0, grid::EFFECTIVE_SPACING);
        let normal = tenfoot_detail_layout_plan(&state);
        assert_eq!(
            normal.typography.metrics.fact_layout_mode,
            DetailFactLayoutMode::TwoColumn
        );
    }

    #[tokio::test]
    async fn d6_detail_action_width_keeps_resume_word_and_neighbor_focus() {
        let mut state = detail_reading_state();
        let mut data = detail_data(&[]);
        data.title = "12 Monkeys".into();
        data.actions = action_specs(
            Some(TenFootDetailActivation::PlaySeriesNextEpisode(SeriesID(
                Uuid::from_u128(5),
            ))),
            "Resume",
            "",
            Some(TenFootDetailActivation::PlayMediaFromStart(
                MediaID::Episode(episode_id(1)),
            )),
        );
        let plan = tenfoot_detail_layout_plan(&state);
        let mut focus =
            TenFootDetailFocusId::Action(TenFootDetailAction::Primary);
        for (label, lines) in
            [("Resume", 1.0), ("Start Over", 2.0), ("Back", 1.0)]
        {
            let mut native = iced_test::Simulator::with_size(
                iced::Settings::default(),
                iced::Size::new(plan.content_width, 8192.0),
                view_hero(&state, &data, Some(&focus), &plan),
            );
            let bounds = native.find(label).unwrap().bounds();
            assert!(
                bounds.height
                    <= plan.typography.tenfoot_focus_label.line_height_px()
                        * lines
                        + 0.1,
                "the actual focused label must keep whole words: {label}, {bounds:?}"
            );
            drop(native);
            focus = data
                .move_focus(Some(&focus), SpatialDirection::Right, 1, 1)
                .unwrap();
        }
        assert_eq!(
            focus,
            TenFootDetailFocusId::Action(TenFootDetailAction::Back)
        );

        state.window_size = iced::Size::new(1920.0, 1080.0);
        state.domains.ui.state.size_provider =
            SizeProvider::new(ScalingContext::new().with_user_scale(1.0));
        state.domains.ui.state.scaled_layout =
            ScaledLayout::new(1.0, grid::EFFECTIVE_SPACING);
        let normal = tenfoot_detail_layout_plan(&state);
        let primary =
            TenFootDetailFocusId::Action(TenFootDetailAction::Primary);
        let mut native = iced_test::Simulator::with_size(
            iced::Settings::default(),
            iced::Size::new(normal.content_width, 8192.0),
            view_hero(&state, &data, Some(&primary), &normal),
        );
        let resume = native.find("Resume").unwrap().bounds();
        let start = native.find("Start Over").unwrap().bounds();
        let back = native.find("Back").unwrap().bounds();
        assert!(
            resume.x < start.x && start.x < back.x,
            "normal1080p retains the established multi-action shelf"
        );
    }

    #[tokio::test]
    async fn d6_detail_reading_one_band_title_uses_actual_action_context() {
        let state = detail_reading_state();
        let plan = tenfoot_detail_layout_plan(&state);
        assert!(
            plan.available_height <= 324.1,
            "use the real max-scale header/body geometry"
        );
        let mut data = detail_data(&[]);
        // The repaired Resume now fits one line. Use the actual two-line
        // episode title to retain a one-band title plus overflowing action context.
        data.title = "Mentally Divergent".into();
        data.actions = action_specs(
            Some(TenFootDetailActivation::PlayMedia(MediaID::Movie(MovieID(
                Uuid::from_u128(7),
            )))),
            "Resume",
            "",
            None,
        );
        let action = TenFootDetailFocusId::Action(TenFootDetailAction::Primary);
        let (title, context) = {
            let mut native = iced_test::Simulator::with_size(
                iced::Settings::default(),
                iced::Size::new(plan.content_width, 8192.0),
                view_hero(&state, &data, Some(&action), &plan),
            );
            let title = native
                .find(iced::widget::Id::new("tenfoot-detail-title"))
                .unwrap()
                .bounds();
            let context = native
                .find(iced::widget::Id::new("tenfoot-detail-title-context"))
                .unwrap()
                .bounds();
            (title, context)
        };
        data.title_height = title.height;
        data.title_page_height = title_page_height(&plan);
        data.title_context_overflows = context.height > plan.available_height;
        data.title_action = Some(TenFootDetailAction::Primary);
        assert!(
            title.height <= data.title_page_height + 0.1
                && context.height > plan.available_height,
            "reproduce the one-band title that is clipped while its action is visible: {title:?}, {context:?}"
        );
        let reading = data
            .move_focus(Some(&action), SpatialDirection::Up, 1, 1)
            .unwrap();
        assert_eq!(reading, TenFootDetailFocusId::Title(0));
        assert_eq!(data.title_pages(), 1);
        let mut native = iced_test::Simulator::with_size(
            iced::Settings::default(),
            iced::Size::new(plan.content_width, 8192.0),
            view_hero(&state, &data, Some(&reading), &plan),
        );
        let band = native.find(focus_reveal_id(&reading)).unwrap().bounds();
        assert!(
            band.height <= plan.available_height + 0.1
                && band.height >= title.height
        );
        assert!(data.activation_for_focus(&reading).is_none());
        assert_eq!(
            data.move_focus(Some(&reading), SpatialDirection::Down, 1, 1),
            Some(action)
        );
    }

    #[tokio::test]
    async fn d6_detail_reading_description_covers_native_copy_without_activation()
     {
        let state = detail_reading_state();
        let plan = tenfoot_detail_layout_plan(&state);
        let mut data = detail_data(&[]);
        data.subtitle =
            "12 Monkeys • Season 1 • Science fiction and adventure".into();
        data.metadata = vec![
            "2015".into(),
            "4 seasons".into(),
            "47 episodes".into(),
            "Ended".into(),
        ];
        data.overview = "A supplied description remains fully readable with native wrapped metadata. ".repeat(8);
        data.description_action = Some(TenFootDetailAction::Primary);
        data.description_page_height =
            (plan.available_height - 8.0 * plan.scale).max(1.0);
        let overlap = [
            DetailTextRole::HeroSubtitle,
            DetailTextRole::Metadata,
            DetailTextRole::HeroOverview,
            DetailTextRole::NoticeBody,
        ]
        .into_iter()
        .map(|role| plan.typography.role(role).line_height_px())
        .fold(1.0_f32, f32::max);
        data.description_stride =
            (data.description_page_height - overlap).max(1.0);
        let bounds = {
            let mut native = iced_test::Simulator::with_size(
                iced::Settings::default(),
                iced::Size::new(plan.content_width, 32000.0),
                view_hero_description(
                    &data,
                    &plan,
                    hero_copy_layout(&data.image, &plan).width,
                ),
            );
            native
                .find(iced::widget::Id::new("tenfoot-detail-description"))
                .unwrap()
                .bounds()
        };
        data.description_height = bounds.height;
        assert!(
            bounds.height > 4.0 * plan.available_height,
            "native overview must not be discarded by a short text budget"
        );
        data.sections =
            facts_section(vec![Some(DetailFact::neutral("Status", "Ended"))]);
        let action = TenFootDetailFocusId::Action(TenFootDetailAction::Primary);
        let mut current = data
            .move_focus(Some(&action), SpatialDirection::Down, 1, 1)
            .unwrap();
        let mut covered = 0.0_f32;
        for page in 0..data.description_pages() {
            assert_eq!(current, TenFootDetailFocusId::Description(page));
            assert!(
                data.activation_for_focus(&current).is_none(),
                "read-only text cannot play, save or mutate watch state"
            );
            let top = page as f32 * data.description_stride;
            assert!(top <= covered, "no skipped native description region");
            let mut native = iced_test::Simulator::with_size(
                iced::Settings::default(),
                iced::Size::new(plan.content_width, 32000.0),
                view_hero(&state, &data, Some(&current), &plan),
            );
            let target =
                native.find(focus_reveal_id(&current)).unwrap().bounds();
            assert!(
                target.height <= plan.available_height + 0.1,
                "reading frame must fit the actual body: {target:?}"
            );
            covered =
                top + (bounds.height - top).min(data.description_page_height);
            current = data
                .move_focus(Some(&current), SpatialDirection::Down, 1, 1)
                .unwrap();
        }
        assert!(covered >= bounds.height - 0.1);
        assert_eq!(current, TenFootDetailFocusId::Metadata(0));
        assert_eq!(
            data.move_focus(Some(&current), SpatialDirection::Up, 1, 1),
            data.description_last_focus()
        );
        assert_eq!(
            data.move_focus(
                Some(&TenFootDetailFocusId::Description(0)),
                SpatialDirection::Up,
                1,
                1
            ),
            Some(action)
        );
    }

    #[tokio::test]
    async fn d6_detail_reading_constrained_rail_caption_uses_natural_native_bounds()
     {
        let state = detail_reading_state();
        let plan = tenfoot_detail_layout_plan(&state);
        let sizes = &state.domains.ui.state.size_provider;
        for mut panel in [
            TenFootDetailPanel {
                season_playback: None,
                id: TenFootDetailPanelId::SeriesSeasons(SeriesID(
                    Uuid::from_u128(5),
                )),
                empty_message: String::new(),
                items: vec![season_item(1)],
            },
            TenFootDetailPanel {
                season_playback: None,
                id: TenFootDetailPanelId::SeasonEpisodes(season_id(1)),
                empty_message: String::new(),
                items: vec![episode_item(2)],
            },
        ] {
            panel.items[0].rail_item.title =
                if matches!(panel.id, TenFootDetailPanelId::SeriesSeasons(_)) {
                    "Season 1"
                } else {
                    "Mentally Divergent"
                }
                .into();
            panel.items[0].rail_item.meta = None;
            panel.items[0].rail_item.badge = None;
            assert!(panel_needs_compact_cards(&panel, &plan));
            let metrics = panel_metrics_for_panel(&panel, &plan);
            assert_eq!(metrics.visible_rows, 1);
            let focus = TenFootDetailFocusId::PanelItem {
                panel: panel.id.clone(),
                item: panel.items[0].id(),
            };
            let rail = panel.media_rail();
            let card = view_panel_card(
                &rail,
                &rail.items[0],
                focus.clone(),
                true,
                metrics,
                &plan,
                sizes,
            );
            let mut native = iced_test::Simulator::with_size(
                iced::Settings::default(),
                iced::Size::new(plan.content_width, 8192.0),
                card,
            );
            let caption = native
                .find(iced::widget::Id::from(format!(
                    "tenfoot-detail-caption:{focus:?}"
                )))
                .unwrap()
                .bounds();
            let target = native.find(focus_reveal_id(&focus)).unwrap().bounds();
            assert!(
                target.height <= plan.available_height + 0.1,
                "selected current target or its full caption must fit: {target:?}"
            );
            assert!(
                caption.height
                    <= plan.typography.rail_title.line_height_px() + 0.1,
                "an absent metadata line must add no empty native row: {caption:?}"
            );
            assert!(caption.width <= plan.content_width);
        }
    }

    #[tokio::test]
    async fn d6_tall_title_native_pages_preserve_all_lines_and_action_return() {
        let mut state = State::new("http://127.0.0.1:9".into());
        state.window_size = iced::Size::new(960.0, 540.0);
        state.domains.ui.state.size_provider =
            SizeProvider::new(ScalingContext::new().with_user_scale(3.0));
        state.domains.ui.state.scaled_layout =
            ScaledLayout::new(3.0, grid::EFFECTIVE_SPACING);
        let plan = tenfoot_detail_layout_plan(&state);
        let mut data = detail_data(&[]);
        data.title = "101 Dalmatians II: Patch's London Adventure".into();
        let opener =
            TenFootDetailFocusId::Action(TenFootDetailAction::StartOver);
        let title_bounds = {
            let hero = view_hero(&state, &data, Some(&opener), &plan);
            let mut ui = iced_test::Simulator::with_size(
                iced::Settings::default(),
                iced::Size::new(plan.content_width, 4096.0),
                hero,
            );
            ui.find(iced::widget::Id::new("tenfoot-detail-title"))
                .unwrap()
                .bounds()
        };
        assert!(
            title_bounds.height > plan.available_height,
            "native title must actually exceed this short body"
        );
        // Feed the real native height, as the production TitleMeasured receipt
        // does, rather than assuming a title line count or text-height estimate.
        data.title_height = title_bounds.height;
        data.title_page_height = title_page_height(&plan);
        data.title_action = Some(TenFootDetailAction::StartOver);
        let mut current = data
            .move_focus(Some(&opener), SpatialDirection::Up, 1, 1)
            .unwrap();
        assert_eq!(current, TenFootDetailFocusId::Title(0));
        let mut covered_bottom = title_bounds.y;
        for page in 0..data.title_pages() {
            assert_eq!(current, TenFootDetailFocusId::Title(page));
            assert!(
                data.activation_for_focus(&current).is_none(),
                "reading cannot play, Save or leave detail"
            );
            let hero = view_hero(&state, &data, Some(&current), &plan);
            let mut ui = iced_test::Simulator::with_size(
                iced::Settings::default(),
                iced::Size::new(plan.content_width, 4096.0),
                hero,
            );
            let native = ui.find(focus_reveal_id(&current)).unwrap();
            let bounds = native.bounds();
            assert!(
                bounds.height <= plan.available_height + 0.01,
                "complete native reading focus fits the actual body: {bounds:?}"
            );
            assert!(
                bounds.y <= covered_bottom + 0.01,
                "reading pages must not skip native title lines"
            );
            covered_bottom = bounds.y + bounds.height;
            drop(native);
            drop(ui);
            current = data
                .move_focus(Some(&current), SpatialDirection::Down, 1, 1)
                .unwrap();
        }
        assert_eq!(
            current, opener,
            "last Down restores the original Start Over action"
        );
        assert!(
            covered_bottom >= title_bounds.y + title_bounds.height,
            "all native title text is covered"
        );
        let mut retained = TenFootDetailState::new();
        retained.focus_id =
            Some(TenFootDetailFocusId::Title(data.title_pages() - 1));
        retained.title_opener = Some(TenFootDetailAction::StartOver);
        data.title_height = 0.0; // old native measurement is invalid after resize
        assert_eq!(
            retained.resolved_focus(&data),
            Some(opener),
            "a no-longer-tall title returns to the same action"
        );
    }

    #[tokio::test]
    async fn d6_short_hero_keeps_primary_action_inside_native_content_after_wrapping()
     {
        let mut data = detail_data(&[]);
        data.title = "A deliberately long title that wraps across the constrained couch hero".into();
        data.subtitle =
            "Movie · Adventure, Science Fiction, Family, Animation".into();
        data.metadata = vec![
            "2026".into(),
            "1h 44m".into(),
            "Resume at 1m · 1% watched".into(),
        ];
        data.overview = "A long supplied overview retains its reading budget while the primary action remains reachable. ".repeat(8);
        let focus = TenFootDetailFocusId::Action(TenFootDetailAction::Primary);
        for scale in [1.0, 1.5] {
            let mut state = State::new("http://127.0.0.1:9".into());
            state.window_size = iced::Size::new(960.0, 540.0);
            state.domains.ui.state.size_provider =
                SizeProvider::new(ScalingContext::new().with_user_scale(scale));
            state.domains.ui.state.scaled_layout = ScaledLayout::new(
                state.domains.ui.state.size_provider.scale,
                grid::EFFECTIVE_SPACING,
            );
            let plan = tenfoot_detail_layout_plan(&state);
            let hero = measure::height_at_least(
                view_hero(&state, &data, Some(&focus), &plan),
                "short-hero".into(),
                hero_height(&plan),
                |_| UiMessage::NoOp,
            );
            let mut ui = iced_test::Simulator::with_size(
                iced::Settings::default(),
                iced::Size::new(plan.content_width, 4096.0),
                hero,
            );
            let action = ui
                .find(focus_reveal_id(&focus))
                .expect("primary action in native layout");
            let bounds = action.bounds();
            let visible = action
                .visible_bounds()
                .expect("primary action not clipped by hero");
            assert!(
                (bounds.height - visible.height).abs() < 0.01
                    && (bounds.width - visible.width).abs() < 0.01,
                "wrapping must grow the hero, not clip its action at scale {scale}: {bounds:?}, {visible:?}"
            );
            assert!(
                bounds.height <= plan.available_height,
                "short title/action context must fit below the measured shell header at scale {scale}: {bounds:?}"
            );
            let mut presentation = TenFootDetailState::new();
            presentation.viewport_height = plan.available_height;
            presentation.scroll_y =
                (bounds.y + bounds.height - plan.available_height).max(0.0);
            let revealed_y = presentation.scroll_y;
            let _ = presentation.scroll_task_for_focus(
                &data,
                &focus,
                &plan,
                plan.available_height,
            );
            assert_eq!(
                presentation.scroll_y, revealed_y,
                "late panel measurements must retain the native action reveal"
            );
        }
    }

    #[tokio::test]
    async fn d6_max_scale_short_header_and_detail_keep_primary_reachable() {
        use crate::domains::ui::shell_ui::tenfoot::{
            self as shell, HEADER_TARGETS, HeaderTarget,
        };
        let mut state = State::new("http://127.0.0.1:9".into());
        state.is_authenticated = true;
        state.interface_mode = crate::state::InterfaceMode::TenFoot;
        state.window_size = iced::Size::new(960.0, 540.0);
        state.domains.settings.preferences.user_scale =
            ferrex_core::player_prelude::UserScale::Custom(3.0);
        state.domains.ui.state.size_provider =
            SizeProvider::new(ScalingContext::new().with_user_scale(3.0));
        state.domains.ui.state.scaled_layout = ScaledLayout::new(
            state.domains.ui.state.size_provider.scale,
            grid::EFFECTIVE_SPACING,
        );

        // This is the reservation observed in the failing production journey:
        // the preferred scaled padding exceeded the remaining native viewport.
        let legacy_plan = solve_detail_layout_with_sizes(
            DetailLayoutInput::from_runtime(
                960.0,
                540.0,
                432.0,
                DetailInterfaceMode::TenFoot,
                &state.domains.ui.state.size_provider,
                &state.domains.ui.state.scaled_layout,
            ),
            &state.domains.ui.state.size_provider,
        );
        assert!(legacy_plan.page_padding_y < legacy_plan.available_height);

        state.domains.ui.state.tenfoot_shell.header_focus =
            Some(HeaderTarget::Home);
        for target in HEADER_TARGETS {
            assert_eq!(
                state.domains.ui.state.tenfoot_shell.header_focus,
                Some(target)
            );
            let header = crate::domains::ui::views::header::view_header(&state);
            let mut ui = iced_test::Simulator::with_size(
                iced::Settings::default(),
                state.window_size,
                header,
            );
            let selected = ui
                .find(iced::widget::Id::from(format!(
                    "tenfoot-header:{target:?}"
                )))
                .expect("each directional destination is rendered");
            let bounds = selected.bounds();
            let visible = selected.visible_bounds().unwrap();
            assert!(
                (bounds.width - visible.width).abs() < 0.01
                    && (bounds.height - visible.height).abs() < 0.01
                    && bounds.x >= 0.0
                    && bounds.x + bounds.width <= state.window_size.width
                    && bounds.y + bounds.height
                        <= super::super::header_height(&state),
                "native header target {target:?} must fit: {bounds:?}, {visible:?}"
            );
            drop(ui);
            let _ = shell::update(
                &mut state,
                shell::Message::Input(
                    crate::common::focus::SpatialAction::Move(
                        SpatialDirection::Right,
                    ),
                ),
            );
        }
        let _ = shell::update(
            &mut state,
            shell::Message::Input(crate::common::focus::SpatialAction::Back),
        );
        assert!(state.domains.ui.state.tenfoot_shell.header_focus.is_none());
        assert_eq!(
            state.domains.settings.preferences.user_scale.scale_factor(),
            3.0,
            "responsive navigation must retain the configured application scale"
        );

        let mut data = detail_data(&[]);
        data.title = "101 Dalmatians II: Patch's London Adventure".into();
        data.actions[0].label = "Resume".into();
        data.actions[0].subtitle.clear();
        data.actions[1].label = "Start Over".into();
        data.actions[1].subtitle.clear();
        data.actions[2].label = "Back".into();
        data.actions[2].subtitle.clear();
        let plan = tenfoot_detail_layout_plan(&state);
        for selected in &data.actions {
            let focus = TenFootDetailFocusId::Action(selected.action);
            let hero = measure::height_at_least(
                view_hero(&state, &data, Some(&focus), &plan),
                "max-scale-hero".into(),
                hero_height(&plan),
                |_| UiMessage::NoOp,
            );
            let mut ui = iced_test::Simulator::with_size(
                iced::Settings::default(),
                iced::Size::new(plan.content_width, 4096.0),
                hero,
            );
            let action = ui.find(focus_reveal_id(&focus)).unwrap();
            let bounds = action.bounds();
            let visible = action.visible_bounds().unwrap();
            let shelf =
                ui.find(action_shelf_reveal_id(&focus)).unwrap().bounds();
            let title = ui.find(data.title.as_str()).unwrap();
            assert!(
                title.bounds().height
                    > plan.typography.hero_title.line_height_px() * 2.0,
                "the actual long title must retain its wrapped words beyond the old two-line cap"
            );
            assert_eq!(
                bounds, shelf,
                "oversized title context must reveal its native action shelf"
            );
            assert!(
                (bounds.height - visible.height).abs() < 0.01
                    && (bounds.width - visible.width).abs() < 0.01
                    && bounds.height <= plan.available_height
                    && bounds.width <= plan.content_width,
                "the full primary target must fit the actual remaining viewport: {bounds:?}, {visible:?}"
            );
            let label = ui.find(selected.label.as_str()).unwrap();
            let visible = label.visible_bounds().unwrap();
            assert!(
                (label.bounds().height - visible.height).abs() < 0.01
                    && (label.bounds().width - visible.width).abs() < 0.01,
                "selected label must remain fully laid out after both navigation edges: {:?}",
                selected.label
            );
        }
    }

    fn season_id(value: u128) -> SeasonID {
        SeasonID(Uuid::from_u128(value))
    }

    fn episode_id(value: u128) -> EpisodeID {
        EpisodeID(Uuid::from_u128(value))
    }

    fn action_spec(action: TenFootDetailAction) -> DetailActionSpec {
        DetailActionSpec {
            action,
            label: format!("{action:?}"),
            subtitle: "Test action".to_string(),
            activation: TenFootDetailActivation::Back,
            source: None,
        }
    }

    fn season_item(index: usize) -> TenFootDetailPanelItem {
        let id = TenFootDetailItemId::Season(season_id(index as u128 + 1));
        let title = format!("Season {index}");
        let rail_item = DetailMediaRailItem::new(
            id.stable_id(),
            title.clone(),
            DetailArtwork::tv_poster(
                match &id {
                    TenFootDetailItemId::Season(id) => id.to_uuid(),
                    TenFootDetailItemId::Episode(_)
                    | TenFootDetailItemId::Credit(_) => unreachable!(),
                },
                None,
                format!("{title} poster"),
            ),
        )
        .with_meta(format!("Season {index}"))
        .with_badge("8 episodes");

        TenFootDetailPanelItem {
            id,
            activation: TenFootDetailActivation::Back,
            rail_item,
        }
    }

    fn episode_item(index: usize) -> TenFootDetailPanelItem {
        let id = TenFootDetailItemId::Episode(episode_id(index as u128 + 1));
        let title = format!("Episode {index}");
        let rail_item = DetailMediaRailItem::new(
            id.stable_id(),
            title.clone(),
            DetailArtwork::still(
                match &id {
                    TenFootDetailItemId::Episode(id) => id.to_uuid(),
                    TenFootDetailItemId::Season(_)
                    | TenFootDetailItemId::Credit(_) => unreachable!(),
                },
                None,
                format!("{title} still"),
            ),
        )
        .with_meta(format!("E{index}"))
        .with_badge("Open details");

        TenFootDetailPanelItem {
            id,
            activation: TenFootDetailActivation::Back,
            rail_item,
        }
    }

    fn detail_data(panel_lengths: &[usize]) -> TenFootDetailData {
        let panels = panel_lengths
            .iter()
            .enumerate()
            .map(|(panel_index, item_count)| TenFootDetailPanel {
                season_playback: None,
                id: if panel_index == 0 {
                    TenFootDetailPanelId::SeasonEpisodes(season_id(1))
                } else {
                    TenFootDetailPanelId::EpisodeSiblings(season_id(
                        panel_index as u128 + 1,
                    ))
                },
                empty_message: "No episodes".to_string(),
                items: (0..*item_count)
                    .map(|item_index| {
                        episode_item(panel_index * 100 + item_index)
                    })
                    .collect(),
            })
            .collect();

        TenFootDetailData {
            eyebrow: "Details".to_string(),
            title: "Focus Fixture".to_string(),
            // Grid fixtures have no descriptive reading stop; reading cases supply real copy.
            subtitle: String::new(),
            metadata: Vec::new(),
            overview: String::new(),
            image: DetailImage::None,
            actions: vec![
                action_spec(TenFootDetailAction::Primary),
                action_spec(TenFootDetailAction::StartOver),
                action_spec(TenFootDetailAction::Back),
            ],
            panels,
            notice: None,
            sections: Vec::new(),
            channel_media: None,
            channel_height: 0.0,
            metadata_height: 0.0,
            metadata_page_height: 1.0,
            title_height: 0.0,
            title_page_height: 1.0,
            title_action: None,
            title_context_overflows: false,
            description_action: None,
            description_height: 0.0,
            description_page_height: 1.0,
            description_stride: 1.0,
            native_panel_heights: HashMap::new(),
            heading_reading_panels: HashSet::new(),
        }
    }

    fn panel_focus(
        data: &TenFootDetailData,
        panel_index: usize,
        item_index: usize,
    ) -> TenFootDetailFocusId {
        let panel = &data.panels[panel_index];
        TenFootDetailFocusId::PanelItem {
            panel: panel.id.clone(),
            item: panel.items[item_index].id(),
        }
    }

    #[test]
    fn season_watch_control_reaches_the_selected_scope_and_rejects_a_stale_selector()
     {
        let mut data = detail_data(&[2]);
        let panel = &mut data.panels[0];
        panel.id =
            TenFootDetailPanelId::SeriesSeasons(SeriesID(Uuid::from_u128(90)));
        panel.items = vec![season_item(0), season_item(1)];
        panel.items[1].rail_item.selected = true;
        let watch = data
            .entry_focus_for_panel_index(&data.panels[0], 0)
            .unwrap();
        assert!(matches!(
            &watch,
            TenFootDetailFocusId::PanelHeading {
                part: PanelHeadingPart::Watch,
                ..
            }
        ));
        assert_eq!(
            data.activation_for_focus(&watch),
            Some(TenFootDetailActivation::ChooseBulkWatch(MediaID::Season(
                season_id(2)
            )))
        );
        let card = data
            .move_focus(Some(&watch), SpatialDirection::Down, 4, 1)
            .unwrap();
        assert_eq!(card, panel_focus(&data, 0, 1));
        assert_eq!(
            data.move_focus(Some(&card), SpatialDirection::Up, 4, 1),
            Some(watch.clone())
        );
        data.panels[0].items[1].rail_item.selected = false;
        data.panels[0].items[0].rail_item.selected = true;
        assert!(!data.contains_focus(&watch));
        assert_eq!(
            data.activation_for_focus(&watch),
            None,
            "a stale season control cannot retarget a new season"
        );
        let fresh = data
            .entry_focus_for_panel_index(&data.panels[0], 1)
            .unwrap();
        assert_eq!(
            data.activation_for_focus(&fresh),
            Some(TenFootDetailActivation::ChooseBulkWatch(MediaID::Season(
                season_id(1)
            )))
        );
    }

    #[tokio::test]
    async fn single_season_watch_action_skips_a_hidden_selector_and_reveals_its_control()
     {
        let mut data = detail_data(&[1, 2]);
        data.panels[0].id =
            TenFootDetailPanelId::SeriesSeasons(SeriesID(Uuid::from_u128(90)));
        data.panels[0].items = vec![season_item(0)];
        data.panels[0].items[0].rail_item.selected = true;
        let watch = data
            .entry_focus_for_panel_index(&data.panels[0], 0)
            .unwrap();
        let next = data
            .move_focus(Some(&watch), SpatialDirection::Down, 4, 1)
            .unwrap();
        assert_eq!(next, panel_focus(&data, 1, 0));
        assert_eq!(
            data.move_focus(Some(&next), SpatialDirection::Up, 4, 1),
            Some(watch.clone())
        );
        assert!(!data.contains_focus(&panel_focus(&data, 0, 0)));
        let state = detail_reading_state();
        let plan = tenfoot_detail_layout_plan(&state);
        let detail = TenFootDetailState::new();
        let mut native = iced_test::Simulator::with_size(
            iced::Settings::default(),
            iced::Size::new(plan.content_width, 8192.0),
            view_panel(
                &state,
                &detail,
                &data.panels[0],
                Some(&watch),
                &plan,
                None,
            ),
        );
        assert!(native.find("Select season").is_err());
        let button = native.find("Watch season…").unwrap().bounds();
        let reveal = native.find(focus_reveal_id(&watch)).unwrap().bounds();
        assert!(button.height <= reveal.height && button.width <= reveal.width);
    }

    #[test]
    fn detail_channel_controls_join_navigation_without_activating_media() {
        let mut data = detail_data(&[3]);
        let media = MediaID::Movie(MovieID(Uuid::from_u128(5)));
        data.channel_media = Some(media);
        let region = TenFootDetailFocusId::ChannelControls(media);
        let opener =
            TenFootDetailFocusId::Action(TenFootDetailAction::StartOver);
        let episode = panel_focus(&data, 0, 0);

        assert_eq!(
            data.move_focus(Some(&opener), SpatialDirection::Down, 3, 1),
            Some(region.clone()),
        );
        assert_eq!(
            data.move_focus(Some(&region), SpatialDirection::Down, 3, 1),
            Some(episode.clone()),
        );
        assert_eq!(
            data.move_focus(Some(&episode), SpatialDirection::Up, 3, 1),
            Some(region.clone()),
        );
        assert!(data.activation_for_focus(&region).is_none());

        // A native focus receipt must keep its shell route, not claim the band.
        use crate::domains::ui::shell_ui::tenfoot::{Message, RemotePoint};
        let point = RemotePoint {
            focus: Some(iced::widget::Id::from("retained-native-action")),
            offsets: HashMap::new(),
        };
        let receipt = DomainMessage::Ui(
            UiShellMessage::TenFoot(Message::RememberRemote {
                scene: "detail-control-receipt".into(),
                point: point.clone(),
                authority: None,
            })
            .into(),
        );
        assert!(!channel_facade_activation(media, &receipt));
        assert!(matches!(
            channel_control_message(media, receipt),
            UiMessage::Shell(UiShellMessage::TenFoot(Message::RememberRemote {
                scene,
                point: retained,
                authority: None,
            })) if scene == "detail-control-receipt" && retained == point
        ));
    }

    #[test]
    fn detail_channel_controls_recovery_never_retargets_changed_media() {
        let mut data = detail_data(&[3]);
        let id = Uuid::from_u128(5);
        let movie = MediaID::Movie(MovieID(id));
        let episode = MediaID::Episode(EpisodeID(id));
        data.channel_media = Some(movie);
        data.channel_height = 230.0;
        let plan = layout_plan(1_280.0, 720.0, 1.0);
        let lower = panel_focus(&data, 0, 0);
        let lower_bounds = data.focus_vertical_bounds(&lower, &plan);
        let detail = TenFootDetailState {
            focus_id: Some(TenFootDetailFocusId::ChannelControls(movie)),
            ..Default::default()
        };
        assert_eq!(detail.resolved_focus(&data), detail.focus_id);

        // The same UUID with a different media type is a different region.
        data.channel_media = Some(episode);
        assert!(!data.contains_focus(detail.focus_id.as_ref().unwrap()));
        assert_eq!(
            detail.resolved_focus(&data),
            Some(TenFootDetailFocusId::Action(TenFootDetailAction::Primary)),
        );
        data.channel_media = None;
        assert_eq!(data.focus_vertical_bounds(&lower, &plan), lower_bounds);
        assert_eq!(
            detail.resolved_focus(&data),
            Some(TenFootDetailFocusId::Action(TenFootDetailAction::Primary)),
        );

        use crate::domains::ui::channels::{
            ChannelsMessage, authoring::personal::Message,
        };
        let activation = DomainMessage::Ui(
            ChannelsMessage::Personal(Message::Mark(movie, true)).into(),
        );
        assert!(!channel_facade_activation(episode, &activation));
        assert!(matches!(
            channel_control_message(episode, activation.clone()),
            UiMessage::NoOp
        ));
        assert!(matches!(
            channel_control_message(movie, activation),
            UiMessage::TenFootDetail(TenFootDetailMessage::ChannelCommand {
                media,
                message,
            }) if media == movie && matches!(*message,
                DomainMessage::Ui(UiMessage::Channels(ChannelsMessage::Personal(
                    Message::Mark(target, true)
                ))) if target == movie
            )
        ));
    }

    #[test]
    fn completion_detail_refresh_keeps_identity_then_uses_same_panel_neighbor()
    {
        let initial = detail_data(&[8]);
        let focus = panel_focus(&initial, 0, 5);
        let mut detail = TenFootDetailState::new();
        detail.focus_id = Some(focus.clone());
        detail.follow_focus_window(&initial, &focus, 3, 2);
        let mut reordered = initial.clone();
        reordered.panels[0].items.swap(0, 5);
        assert_eq!(detail.resolved_focus(&reordered), Some(focus.clone()));
        // Record the moved identity's actual index before a later removal.
        detail.follow_focus_window(&reordered, &focus, 3, 2);
        reordered.panels[0].items.remove(0);
        assert_eq!(
            detail.resolved_focus(&reordered),
            Some(panel_focus(&reordered, 0, 0))
        );
        let mut shortened = initial.clone();
        detail.follow_focus_window(&initial, &focus, 3, 2);
        shortened.panels[0].items.truncate(3);
        assert_eq!(
            detail.resolved_focus(&shortened),
            Some(panel_focus(&shortened, 0, 2))
        );
        shortened.panels[0].items.clear();
        assert_eq!(
            detail.resolved_focus(&shortened),
            Some(TenFootDetailFocusId::Action(TenFootDetailAction::Primary))
        );
    }

    #[test]
    fn detail_read_only_credits_preserve_occurrences_and_disable_person_navigation()
     {
        let member: ferrex_model::details::CastMember = serde_json::from_value(serde_json::json!({
            "id": 12, "name": "Alex Sample", "character": "Pilot", "order": 0, "image_slot": 0
        })).expect("existing credit DTO");
        let media = MediaID::Movie(MovieID(Uuid::from_u128(5)));
        let panels = credit_panels(
            media,
            &[member.clone(), member.clone()],
            &[],
            &[member],
        );
        assert_eq!(panels.len(), 2);
        assert_eq!(panels[0].items.len(), 2);
        assert_ne!(panels[0].items[0].id(), panels[0].items[1].id());
        assert_eq!(panels[0].items[0].rail_item.title, "Alex Sample");
        assert_eq!(panels[0].items[0].rail_item.meta.as_deref(), Some("Pilot"));
        assert!(matches!(
            panels[0].items[0].rail_item.artwork,
            DetailArtwork::Profile { image_id: None, .. }
        ));
        for panel in &panels {
            assert!(matches!(
                panel.media_rail().activation_policy,
                DetailRailActivationPolicy::Disabled
            ));
            assert!(panel.items.iter().all(|item| matches!(
                item.activation,
                TenFootDetailActivation::Inspect
            )));
        }
        assert!(
            facts_section(vec![
                optional_fact("Status", None),
                optional_fact("Production", Some(" "))
            ])
            .is_empty()
        );
        assert!(technical_section(None, None).is_none());
    }

    #[test]
    fn detail_read_only_navigation_pages_metadata_then_reaches_credits_without_activation()
     {
        let mut data = detail_data(&[]);
        data.sections = facts_section(vec![Some(DetailFact::neutral(
            "Status", "Released",
        ))]);
        data.metadata_height = 600.0;
        data.metadata_page_height = 200.0;
        data.panels = vec![TenFootDetailPanel {
            season_playback: None,
            id: TenFootDetailPanelId::Credits(
                MediaID::Movie(MovieID(Uuid::from_u128(5))),
                CreditKind::Cast,
            ),
            empty_message: String::new(),
            items: vec![credit_item(
                "credit".into(),
                "Alex Sample",
                "Pilot",
                None,
                Uuid::from_u128(12),
            )],
        }];
        let action = TenFootDetailFocusId::Action(TenFootDetailAction::Primary);
        assert_eq!(
            data.move_focus(Some(&action), SpatialDirection::Down, 4, 1),
            Some(TenFootDetailFocusId::Metadata(0))
        );
        for page in 0..2 {
            let focus = TenFootDetailFocusId::Metadata(page);
            assert!(data.activation_for_focus(&focus).is_none());
            assert_eq!(
                data.move_focus(Some(&focus), SpatialDirection::Down, 4, 1),
                Some(TenFootDetailFocusId::Metadata(page + 1))
            );
        }
        let credit = panel_focus(&data, 0, 0);
        assert_eq!(
            data.move_focus(
                Some(&TenFootDetailFocusId::Metadata(2)),
                SpatialDirection::Down,
                4,
                1
            ),
            Some(credit.clone())
        );
        assert_eq!(
            data.move_focus(Some(&credit), SpatialDirection::Up, 4, 1),
            Some(TenFootDetailFocusId::Metadata(2))
        );
        assert_eq!(
            data.move_focus(
                Some(&TenFootDetailFocusId::Metadata(0)),
                SpatialDirection::Up,
                4,
                1
            ),
            Some(action)
        );
    }

    #[test]
    fn panel_rails_use_stable_unified_identity() {
        let series = SeriesID(Uuid::from_u128(11));
        let season = season_id(12);
        let seasons_panel = TenFootDetailPanel {
            season_playback: None,
            id: TenFootDetailPanelId::SeriesSeasons(series),
            empty_message: "No seasons".to_string(),
            items: vec![season_item(0)],
        };
        let episodes_panel = TenFootDetailPanel {
            season_playback: None,
            id: TenFootDetailPanelId::SeasonEpisodes(season),
            empty_message: "No episodes".to_string(),
            items: vec![episode_item(0)],
        };

        let seasons_rail = seasons_panel.media_rail();
        assert_eq!(
            seasons_rail.carousel_key,
            Some(CarouselKey::ShowSeasons(series.to_uuid()))
        );
        assert_eq!(seasons_rail.kind, DetailRailKind::Seasons);
        assert_eq!(seasons_rail.card_variant, DetailRailCardVariant::Poster);
        assert!(seasons_rail.stable_key.contains("tenfoot:series:"));
        assert!(seasons_rail.items[0].stable_id.starts_with("season:"));
        assert_eq!(
            seasons_rail.items[0].image_request_kind,
            crate::domains::ui::views::detail::DetailRailImageRequestKind::Poster
        );
        assert!(seasons_rail.items[0].on_press.is_some());

        let episodes_rail = episodes_panel.media_rail();
        assert_eq!(
            episodes_rail.carousel_key,
            Some(CarouselKey::SeasonEpisodes(season.to_uuid()))
        );
        assert_eq!(episodes_rail.kind, DetailRailKind::Episodes);
        assert_eq!(
            episodes_rail.card_variant,
            DetailRailCardVariant::StillWide
        );
        assert!(episodes_rail.stable_key.contains("tenfoot:season:"));
        assert!(episodes_rail.items[0].stable_id.starts_with("episode:"));
        assert_eq!(
            episodes_rail.items[0].image_request_kind,
            crate::domains::ui::views::detail::DetailRailImageRequestKind::Still
        );
        assert_eq!(
            episodes_rail.activation_policy,
            DetailRailActivationPolicy::Navigate
        );
    }

    #[test]
    fn focus_movement_uses_columns_from_viewport_plans() {
        let data = detail_data(&[8, 6]);
        let hd = layout_plan(1_280.0, 800.0, 1.0);
        let full_hd = layout_plan(1_920.0, 1_080.0, 1.0);
        let hd_columns = visible_panel_columns_for_width(1_280.0, &hd);
        let full_hd_columns =
            visible_panel_columns_for_width(1_920.0, &full_hd);

        assert_eq!(hd_columns, 3);
        assert_eq!(full_hd_columns, 5);
        let hd_rows = panel_rows(&hd);
        let full_hd_rows = panel_rows(&full_hd);

        assert_eq!(
            data.move_focus(
                Some(&TenFootDetailFocusId::Action(
                    TenFootDetailAction::Primary,
                )),
                SpatialDirection::Down,
                hd_columns,
                hd_rows,
            ),
            Some(panel_focus(&data, 0, 0))
        );
        assert_eq!(
            data.move_focus(
                Some(&panel_focus(&data, 0, 1)),
                SpatialDirection::Up,
                hd_columns,
                hd_rows,
            ),
            Some(TenFootDetailFocusId::Action(TenFootDetailAction::StartOver))
        );
        assert_eq!(
            data.move_focus(
                Some(&panel_focus(&data, 0, 2)),
                SpatialDirection::Down,
                hd_columns,
                hd_rows,
            ),
            Some(panel_focus(&data, 0, 5))
        );
        assert_eq!(
            data.move_focus(
                Some(&panel_focus(&data, 0, 5)),
                SpatialDirection::Down,
                hd_columns,
                hd_rows,
            ),
            Some(panel_focus(&data, 1, 2))
        );
        assert_eq!(
            data.move_focus(
                Some(&panel_focus(&data, 0, 2)),
                SpatialDirection::Down,
                full_hd_columns,
                full_hd_rows,
            ),
            Some(panel_focus(&data, 0, 7))
        );
    }

    #[test]
    fn one_row_poster_panel_navigation_drops_to_next_panel() {
        let data = TenFootDetailData {
            eyebrow: "Details".to_string(),
            title: "Mixed Fixture".to_string(),
            subtitle: "Fixture".to_string(),
            metadata: Vec::new(),
            overview: "Overview".to_string(),
            image: DetailImage::None,
            actions: vec![action_spec(TenFootDetailAction::Primary)],
            panels: vec![
                TenFootDetailPanel {
                    season_playback: None,
                    id: TenFootDetailPanelId::SeriesSeasons(SeriesID(
                        Uuid::from_u128(1),
                    )),
                    empty_message: "No seasons".to_string(),
                    items: (0..8).map(season_item).collect(),
                },
                TenFootDetailPanel {
                    season_playback: None,
                    id: TenFootDetailPanelId::SeasonEpisodes(season_id(2)),
                    empty_message: "No episodes".to_string(),
                    items: (0..8).map(episode_item).collect(),
                },
            ],
            notice: None,
            sections: Vec::new(),
            channel_media: None,
            channel_height: 0.0,
            metadata_height: 0.0,
            metadata_page_height: 1.0,
            title_height: 0.0,
            title_page_height: 1.0,
            title_action: None,
            title_context_overflows: false,
            description_action: None,
            description_height: 0.0,
            description_page_height: 1.0,
            description_stride: 1.0,
            native_panel_heights: HashMap::new(),
            heading_reading_panels: HashSet::new(),
        };
        let plan = layout_plan(1_280.0, 720.0, 1.0);
        let first_focus = panel_focus(&data, 0, 0);
        let (columns, rows) =
            data.panel_grid_for_focus(Some(&first_focus), 1_280.0, &plan);

        assert_eq!(rows, 1);
        assert_eq!(
            data.move_focus(
                Some(&first_focus),
                SpatialDirection::Down,
                columns,
                rows,
            ),
            Some(panel_focus(&data, 1, 0))
        );
    }

    #[test]
    fn focus_vertical_bounds_follow_viewport_layout_plans() {
        let data = detail_data(&[8, 6]);
        let full_hd = layout_plan(1_920.0, 1_080.0, 1.0);
        let short = layout_plan(1_280.0, 560.0, 1.0);
        let action_focus =
            TenFootDetailFocusId::Action(TenFootDetailAction::Primary);
        let first_panel_focus = panel_focus(&data, 0, 0);
        let second_panel_focus = panel_focus(&data, 1, 0);

        assert_eq!(panel_rows(&full_hd), 2);
        assert_eq!(panel_rows(&short), 1);
        assert_eq!(
            data.focus_vertical_bounds(&action_focus, &full_hd),
            Some((full_hd.page_padding_y, hero_height(&full_hd)))
        );

        let first_panel_bounds = data
            .focus_vertical_bounds(&first_panel_focus, &full_hd)
            .expect("first panel bounds");
        assert!(
            (first_panel_bounds.0
                - (full_hd.page_padding_y
                    + hero_height(&full_hd)
                    + full_hd.hero_gap))
                .abs()
                < 0.01
        );
        assert!((first_panel_bounds.1 - panel_height(&full_hd)).abs() < 0.01);

        let second_panel_bounds = data
            .focus_vertical_bounds(&second_panel_focus, &full_hd)
            .expect("second panel bounds");
        assert!(
            (second_panel_bounds.0
                - (first_panel_bounds.0
                    + panel_height(&full_hd)
                    + full_hd.hero_gap))
                .abs()
                < 0.01
        );

        let short_panel_bounds = data
            .focus_vertical_bounds(&first_panel_focus, &short)
            .expect("short panel bounds");
        assert!(short_panel_bounds.0 < first_panel_bounds.0);
        assert!(short_panel_bounds.1 < first_panel_bounds.1);
    }

    #[test]
    fn tenfoot_viewport_matrix_keeps_actions_inside_hero_copy_width() {
        let matrix = [
            (1_280.0, 720.0),
            (1_280.0, 800.0),
            (1_366.0, 768.0),
            (1_920.0, 1_080.0),
            (2_560.0, 1_440.0),
        ];

        for (width, height) in matrix {
            let plan = layout_plan(width, height, 1.0);
            let copy_width = hero_copy_layout(&DetailImage::None, &plan).width;
            let action_row_width = 3.0 * plan.action_cluster.button_width
                + 2.0 * plan.action_cluster.gap;
            let columns = visible_panel_columns_for_width(width, &plan);

            assert!(
                action_row_width <= copy_width + 0.01,
                "primary/start-over/back row should fit at {width}x{height}: actions={action_row_width}, copy={copy_width}"
            );
            assert!(columns >= 3, "panel focus grid should stay readable");
            assert!(panel_rows(&plan) >= 1);
            assert!(panel_height(&plan) < height);
        }
    }

    #[test]
    fn tenfoot_detail_text_roles_keep_couch_distance_hierarchy() {
        let plan = layout_plan(1_920.0, 1_080.0, 1.0);
        let title = role_text_style(
            &plan,
            DetailTextRole::HeroTitle,
            plan.typography.metrics.hero_copy_width,
        );
        let subtitle = role_text_style(
            &plan,
            DetailTextRole::HeroSubtitle,
            plan.typography.metrics.hero_copy_width,
        );
        let metadata = role_text_style(
            &plan,
            DetailTextRole::Metadata,
            plan.typography.metrics.hero_copy_width,
        );
        let overview = role_text_style(
            &plan,
            DetailTextRole::HeroOverview,
            plan.typography.metrics.hero_copy_width,
        );

        assert_eq!(title.max_lines(), Some(2));
        assert!(title.size > subtitle.size);
        assert!(subtitle.size > metadata.size);
        assert!(overview.size >= metadata.size);
        assert!(metadata.size >= 16.0);
        assert!(metadata.measure <= plan.typography.metrics.hero_copy_width);
    }

    #[test]
    fn panel_card_metrics_keep_shader_cards_bounded_for_tv_viewports() {
        for (width, height) in [(1_280.0, 720.0), (1_920.0, 1_080.0)] {
            let plan = layout_plan(width, height, 1.0);
            let poster_metrics = panel_metrics_for_id(
                &TenFootDetailPanelId::SeriesSeasons(SeriesID(
                    Uuid::from_u128(1),
                )),
                &plan,
            );
            let still_metrics = panel_metrics_for_id(
                &TenFootDetailPanelId::SeasonEpisodes(season_id(2)),
                &plan,
            );
            let poster_columns =
                visible_panel_columns_for_metrics(width, &plan, poster_metrics);
            let still_columns =
                visible_panel_columns_for_metrics(width, &plan, still_metrics);

            assert_eq!(poster_metrics.variant, DetailRailCardVariant::Poster);
            assert_eq!(still_metrics.variant, DetailRailCardVariant::StillWide);
            assert_eq!(poster_metrics.visible_rows, 1);
            assert_eq!(still_metrics.visible_rows, panel_rows(&plan));
            assert!(poster_metrics.text_zone_height > 0.0);
            assert!(still_metrics.text_zone_height > 0.0);
            assert!(poster_metrics.card_height < height * 0.65);
            assert!(panel_height_for_metrics(&plan, poster_metrics) < height);
            assert!(panel_height_for_metrics(&plan, still_metrics) < height);
            assert!((3..=7).contains(&poster_columns));
            assert!((3..=5).contains(&still_columns));
        }
    }

    #[test]
    fn action_typography_fits_focus_safe_button_targets() {
        let matrix = [
            (1_280.0, 720.0, 1.0),
            (1_920.0, 1_080.0, 1.0),
            (1_920.0, 1_080.0, 1.25),
        ];

        for (width, height, scale) in matrix {
            let plan = layout_plan(width, height, scale);
            let label = action_label_style_for_focus(&plan, false);
            let focused_label = action_label_style_for_focus(&plan, true);
            let subtitle = action_subtitle_style(&plan);
            let [vertical_padding, _] = action_button_padding(&plan);
            let text_height = text_budget_height(label).expect("label budget")
                + action_text_spacing(&plan)
                + text_budget_height(subtitle).expect("subtitle budget");
            let focused_text_height = text_budget_height(focused_label)
                .expect("focused label budget")
                + action_text_spacing(&plan)
                + text_budget_height(subtitle).expect("subtitle budget");

            assert!(label.size > subtitle.size);
            assert!(focused_label.size >= label.size);
            assert!(subtitle.size >= plan.typography.metadata.size * 0.90);
            assert_eq!(label.max_lines(), Some(1));
            assert_eq!(focused_label.max_lines(), Some(1));
            assert_eq!(subtitle.max_lines(), Some(1));
            assert!(action_button_text_measure(&plan) > 0.0);
            assert!(
                text_height + vertical_padding * 2.0
                    <= plan.action_cluster.button_height + 0.01,
                "action text stack should fit at {width}x{height} scale {scale}"
            );
            assert!(
                focused_text_height + vertical_padding * 2.0
                    <= plan.action_cluster.button_height + 0.01,
                "focused action text stack should fit at {width}x{height} scale {scale}"
            );
        }
    }

    #[test]
    fn focus_follow_scroll_keeps_theater_plate_anchor_in_content_space() {
        let data = detail_data(&[8, 8]);
        let plan = layout_plan(1_280.0, 720.0, 1.0);
        let mut detail = TenFootDetailState::new();
        detail.viewport_height = 720.0;
        let focus = panel_focus(&data, 1, 0);
        let base_plate = plan.theater_plate_layout(detail.scroll_y);

        let _ = detail.scroll_task_for_focus(&data, &focus, &plan, 720.0);
        let scrolled_plate = plan.theater_plate_layout(detail.scroll_y);

        assert!(detail.scroll_y > 0.0);
        assert!(scrolled_plate.content_rect.y < base_plate.content_rect.y);
        assert_eq!(scrolled_plate.scrim_rect.y, base_plate.scrim_rect.y);
    }

    #[test]
    fn action_specs_preserve_tv_recovery_paths() {
        let media_id = MediaID::Movie(MovieID(Uuid::from_u128(42)));
        let actions = action_specs(
            Some(TenFootDetailActivation::PlayMedia(media_id.clone())),
            "Resume",
            "Continue watching",
            Some(TenFootDetailActivation::PlayMediaFromStart(media_id)),
        )
        .into_iter()
        .map(|spec| spec.action)
        .collect::<Vec<_>>();

        assert_eq!(
            actions,
            vec![
                TenFootDetailAction::Primary,
                TenFootDetailAction::StartOver,
                TenFootDetailAction::Back,
            ]
        );

        let unavailable_actions =
            action_specs(None, "Play", "Unavailable", None)
                .into_iter()
                .map(|spec| spec.action)
                .collect::<Vec<_>>();
        assert_eq!(unavailable_actions, vec![TenFootDetailAction::Back]);
    }

    #[test]
    fn tenfoot_stage_surfaces_use_theater_plate_shelves() {
        let plan = layout_plan(1_280.0, 720.0, 1.0);
        let foreground = plan.foreground_stage(0.0);
        let stage = tenfoot_surface_tokens(
            &plan,
            DetailForegroundSurface::StageField,
            DetailTone::Neutral,
        );
        let projection = tenfoot_surface_tokens(
            &plan,
            DetailForegroundSurface::ProjectionShelf,
            DetailTone::Neutral,
        );
        let control = tenfoot_surface_tokens(
            &plan,
            DetailForegroundSurface::ControlShelf,
            DetailTone::Neutral,
        );
        let rail = tenfoot_surface_tokens(
            &plan,
            DetailForegroundSurface::RailBand,
            DetailTone::Neutral,
        );

        assert_eq!(projection.border_width, 0.0);
        assert_eq!(control.border_width, 0.0);
        assert_eq!(rail.border_width, 0.0);
        assert!(projection.background.a > stage.background.a);
        assert_ne!(projection.background, rail.background);
        assert_ne!(control.background, rail.background);
        assert!(control.shadow_blur > 0.0);
        assert!(
            (hero_height(&plan) - foreground.stage.rect.height).abs() < 0.01
        );

        let action_row_width = 3.0 * plan.action_cluster.button_width
            + 2.0 * plan.action_cluster.gap;
        assert!(
            action_row_width <= foreground.control_shelf.rect.width + 0.01,
            "control shelf should hold primary/start-over/back actions"
        );
        assert!(
            foreground.control_shelf.rect.y
                >= foreground.readable_copy_lobe.text_rect.y
        );
    }

    #[test]
    fn tenfoot_panel_bands_track_stage_geometry_and_focus_bounds() {
        for (width, height) in [(1_280.0, 720.0), (1_920.0, 1_080.0)] {
            let plan = layout_plan(width, height, 1.0);
            let foreground = plan.foreground_stage(0.0);
            let columns = visible_panel_columns_for_width(width, &plan);
            let rows = panel_rows(&plan);
            let visible_span = columns as f32 * plan.rail.card_width
                + columns.saturating_sub(1) as f32 * plan.rail.gap;

            assert_eq!(foreground.rail_deck.visible_rows, rows);
            assert!(
                (foreground.rail_deck.visible_span - visible_span).abs() < 0.01,
                "panel band visible span should match focus grid at {width}x{height}"
            );
            assert!(visible_span <= foreground.stage.stage_width + 0.01);
            assert!(panel_band_padding(&plan) >= 16.0);
            assert!(panel_height(&plan) > foreground.rail_deck.rect.height);

            let data = detail_data(&[columns * rows + 1]);
            let focus = panel_focus(&data, 0, 0);
            let bounds = data
                .focus_vertical_bounds(&focus, &plan)
                .expect("panel focus bounds");
            assert!((bounds.1 - panel_height(&plan)).abs() < 0.01);
            let header_height = plan.viewport_height - plan.available_height;
            assert!(bounds.0 + header_height >= foreground.stage.rect.bottom());
        }
    }

    fn button_background_alpha(style: &button::Style) -> f32 {
        match &style.background {
            Some(Background::Color(color)) => color.a,
            _ => 0.0,
        }
    }

    #[test]
    fn focused_button_style_keeps_visible_dpad_ring() {
        let plan = layout_plan(1_280.0, 720.0, 1.0);
        let tokens = tenfoot_surface_tokens(
            &plan,
            DetailForegroundSurface::ControlShelf,
            DetailTone::Accent,
        );
        let focused = tenfoot_button_style(tokens, DetailTone::Accent, true)(
            &Theme::Dark,
            button::Status::Active,
        );
        let resting = tenfoot_button_style(tokens, DetailTone::Accent, false)(
            &Theme::Dark,
            button::Status::Active,
        );

        assert!(focused.border.width >= 4.0);
        assert!(focused.border.width > resting.border.width);
        assert_eq!(focused.border.color, theme::MediaServerTheme::ACCENT);
        assert!(button_background_alpha(&focused) >= 0.95);
        assert!(focused.shadow.blur_radius > resting.shadow.blur_radius);
        assert!(focused.shadow.color.a >= 0.70);
    }

    /// Library-backed series detail: `seasons` x `episodes` episodes and
    /// `cast` credits installed as one catalogue bundle (the same path the
    /// browse profile uses), with a current authority and focused main window.
    /// With `tied`, each season's second episode reuses episode number 1, so
    /// ordering ties are resolved by the repository's stable order.
    pub(crate) async fn series_detail_state(
        seasons: u16,
        episodes: u16,
        cast: usize,
        tied: bool,
    ) -> (State, SeriesID, Vec<SeasonID>, Vec<EpisodeID>) {
        series_detail_state_with_seasons(
            &(1..=seasons).collect::<Vec<_>>(),
            episodes,
            cast,
            tied,
        )
        .await
    }

    async fn series_detail_state_with_seasons(
        season_numbers: &[u16],
        episodes: u16,
        cast: usize,
        tied: bool,
    ) -> (State, SeriesID, Vec<SeasonID>, Vec<EpisodeID>) {
        use crate::infra::repository::media_repo::MediaRepo;
        use ferrex_core::player_prelude::{
            EpisodeReference, MediaFile, SeasonReference, Series,
            SeriesBundleResponse,
        };
        use ferrex_model::numbers::{EpisodeNumber, SeasonNumber};
        use ferrex_player_api::{
            services::api::ApiService, testing::TestApiService,
        };
        use ferrex_player_auth::{
            AuthenticationFlow, types::AuthenticationMode,
        };
        let api =
            std::sync::Arc::new(TestApiService::new("http://127.0.0.1:9"));
        let user = api.fetch_current_user().await.unwrap();
        let mut libraries = api.fetch_libraries().await.unwrap();
        for library in &mut libraries {
            library.media = None;
        }
        let library_id = libraries[0].id;
        let mut state = detail_reading_state();
        state.api_service = api.clone();
        state.domains.media.state.api_service = Some(api);
        state.domains.auth.state.is_authenticated = true;
        state.domains.auth.state.auth_flow =
            AuthenticationFlow::Authenticated {
                user,
                mode: AuthenticationMode::Online,
            };
        crate::connection::testing::bind(&mut state);
        state.window_size = iced::Size::new(1920.0, 1080.0);
        state.domains.ui.state.size_provider =
            SizeProvider::new(ScalingContext::new().with_user_scale(1.0));
        state.domains.ui.state.scaled_layout =
            ScaledLayout::new(1.0, grid::EFFECTIVE_SPACING);
        let window = iced::window::Id::unique();
        state
            .windows
            .set(crate::domains::ui::windows::WindowKind::Main, window);
        state.windows.focused = Some(window);

        let now = chrono::Utc::now();
        let images = ferrex_model::image::MediaImages::default();
        let series_id = SeriesID(Uuid::from_u128(0x5e_0000_0000));
        let credits = (0..cast)
            .map(|i| {
                serde_json::json!({
                    "id": i,
                    "name": format!("Performer {i}"),
                    "character": format!("Character {i}"),
                    "order": i
                })
            })
            .collect::<Vec<_>>();
        let series = Series {
            id: series_id,
            library_id,
            tmdb_id: 1,
            title: "Profile Series".to_string().into(),
            details: serde_json::from_value(serde_json::json!({
                "id": 1,
                "name": "Profile Series",
                "overview": "A synthetic series used to profile the ten-foot detail page.",
                "external_ids": {},
                "images": images,
                "cast": credits,
                "crew": [],
                "available_episodes": season_numbers.len() * episodes as usize
            }))
            .unwrap(),
            endpoint: ferrex_model::urls::SeriesURL::from(
                "/series/profile".to_string(),
            ),
            discovered_at: now,
            created_at: now,
            theme_color: None,
        };
        let mut season_ids = Vec::new();
        let mut episode_ids = Vec::new();
        let mut season_refs = Vec::new();
        let mut episode_refs = Vec::new();
        for &season in season_numbers {
            let season_id =
                SeasonID(Uuid::from_u128(0x5e_0001_0000 + season as u128));
            season_ids.push(season_id);
            season_refs.push(SeasonReference {
                id: season_id,
                library_id,
                season_number: SeasonNumber::new(season),
                series_id,
                tmdb_series_id: 1,
                details: serde_json::from_value(serde_json::json!({
                    "id": season,
                    "season_number": season,
                    "name": format!("Season {season}"),
                    "episode_count": episodes,
                    "external_ids": {},
                    "images": images
                }))
                .unwrap(),
                endpoint: ferrex_model::urls::SeasonURL::from_string(format!(
                    "/season/{season}"
                )),
                discovered_at: now,
                created_at: now,
                theme_color: None,
            });
            for episode in 1..=episodes {
                let episode_id = EpisodeID(Uuid::from_u128(
                    0x5e_0002_0000 + season as u128 * 1_000 + episode as u128,
                ));
                episode_ids.push(episode_id);
                let number = if tied && episode == 2 { 1 } else { episode };
                episode_refs.push(EpisodeReference {
                    id: episode_id,
                    library_id,
                    episode_number: EpisodeNumber::new(number),
                    season_number: SeasonNumber::new(season),
                    season_id,
                    series_id,
                    tmdb_series_id: 1,
                    details: serde_json::from_value(serde_json::json!({
                        "id": season as u64 * 1_000 + episode as u64,
                        "episode_number": episode,
                        "season_number": season,
                        "name": format!("Episode {episode} of season {season}"),
                        "cast": [],
                        "external_ids": {},
                        "images": images
                    }))
                    .unwrap(),
                    endpoint: ferrex_model::urls::EpisodeURL::from_string(
                        "/stream/file".to_string(),
                    ),
                    file: MediaFile {
                        id: episode_id.to_uuid(),
                        media_id: MediaID::Episode(episode_id),
                        path: std::path::PathBuf::from("/tmp/profile.mkv"),
                        filename: "profile.mkv".to_string(),
                        size: 1,
                        discovered_at: now,
                        created_at: now,
                        media_file_metadata: None,
                        library_id,
                    },
                    discovered_at: now,
                    created_at: now,
                });
            }
        }
        // Reverse the bundle order so repository sorting, not insertion
        // order, owns the canonical (season, episode) order.
        season_refs.reverse();
        episode_refs.reverse();
        let mut repo = MediaRepo::new(
            rkyv::to_bytes::<rkyv::rancor::Error>(&libraries).unwrap(),
        )
        .unwrap();
        repo.install_series_bundle_internal(
            library_id,
            series_id,
            rkyv::to_bytes::<rkyv::rancor::Error>(&SeriesBundleResponse {
                library_id,
                series_id,
                series,
                seasons: season_refs,
                episodes: episode_refs,
            })
            .unwrap(),
        )
        .unwrap();
        *state.media_repo.write() = Some(repo);
        state.domains.ui.state.view =
            crate::domains::ui::types::ViewState::SeriesDetail { series_id };
        assert!(LayoutWitness::capture(&state).is_some());
        assert!(presentation_active(&state));
        (state, series_id, season_ids, episode_ids)
    }

    #[derive(Default)]
    struct RenderedText(Vec<String>);
    impl iced::advanced::widget::Operation for RenderedText {
        fn traverse(
            &mut self,
            operate: &mut dyn FnMut(&mut dyn iced::advanced::widget::Operation),
        ) {
            operate(self);
        }
        fn text(
            &mut self,
            _id: Option<&iced::widget::Id>,
            bounds: iced::Rectangle,
            content: &str,
        ) {
            self.0.push(format!("{content}@{bounds:?}"));
        }
    }

    fn summarize(samples: &mut [f64]) -> String {
        let first = samples[0];
        samples.sort_by(f64::total_cmp);
        format!(
            "first={first:.3}ms median={:.3}ms p90={:.3}ms max={:.3}ms n={}",
            samples[samples.len() / 2],
            samples[samples.len() * 9 / 10],
            samples[samples.len() - 1],
            samples.len()
        )
    }

    /// Explicit CPU profile of the ten-foot series detail (10 seasons x 24
    /// episodes, 40 cast): 120 view()+layout passes over a retained cache,
    /// PanelBandMeasured round trips and D-pad moves. The digest line pins the
    /// rendered text tree, focus, scroll and episode selection across runs.
    #[tokio::test]
    #[ignore = "explicit CPU profile; native renderer initialization and isolated XDG required"]
    async fn tenfoot_series_detail_cpu_profile() {
        use crate::common::focus::SpatialAction;
        use iced::advanced::renderer::Headless;
        use iced_test::runtime::{UserInterface, user_interface};
        use std::time::Instant;
        const PASSES: usize = 120;
        let (mut state, series_id, _seasons, episodes) =
            series_detail_state(10, 24, 40, false).await;
        let mut watch = ferrex_core::player_prelude::UserWatchState::new();
        watch.completed.insert(episodes[0].to_uuid());
        watch.completed.insert(episodes[1].to_uuid());
        state.domains.media.state.user_watch_state = Some(watch);
        let mut renderer = <iced::Renderer as Headless>::new(
            iced::Font::DEFAULT,
            iced::Pixels(16.0),
            None,
        )
        .await
        .expect("headless native renderer");
        let size = state.window_size;
        let mut cache = user_interface::Cache::default();
        let mut view_ms = Vec::with_capacity(PASSES);
        let mut view_layout_ms = Vec::with_capacity(PASSES);
        for _ in 0..PASSES {
            let start = Instant::now();
            let element = view_tenfoot_detail(&state);
            view_ms.push(start.elapsed().as_secs_f64() * 1000.0);
            let ui = UserInterface::build(element, size, cache, &mut renderer);
            cache = ui.into_cache();
            view_layout_ms.push(start.elapsed().as_secs_f64() * 1000.0);
        }

        let media = MediaID::Series(series_id);
        let witness = LayoutWitness::capture(&state).unwrap();
        let plan = tenfoot_detail_layout_plan(&state);
        let data = TenFootDetailData::from_state(&state);
        let panel = data.panels[1].clone();
        let caption_revision = panel_caption_revision(&panel);
        let mut band_ms = Vec::with_capacity(PASSES);
        let mut band_units = 0;
        for pass in 0..PASSES {
            let message = TenFootDetailMessage::PanelBandMeasured {
                media,
                witness: witness.clone(),
                panel: panel.id.clone(),
                width: plan.content_width.to_bits(),
                viewport_height: plan.viewport_height.to_bits(),
                scale: plan.scale.to_bits(),
                caption_revision,
                height: 600.0 + pass as f32,
            };
            let start = Instant::now();
            let result = update_tenfoot_detail(&mut state, message);
            band_ms.push(start.elapsed().as_secs_f64() * 1000.0);
            band_units += result.task.units();
        }

        // Down into the seasons rail, then walk the episodes rail and back.
        let mut move_ms = Vec::with_capacity(PASSES);
        let mut move_units = 0;
        let mut trail = Vec::new();
        for pass in 0..PASSES {
            let direction = match pass {
                0 | 1 => SpatialDirection::Down,
                pass if (pass / 20) % 2 == 0 => SpatialDirection::Right,
                _ => SpatialDirection::Left,
            };
            let start = Instant::now();
            let result = crate::domains::ui::shell_ui::tenfoot::content_input(
                &mut state,
                SpatialAction::Move(direction),
            );
            move_ms.push(start.elapsed().as_secs_f64() * 1000.0);
            move_units += result.task.units();
            let detail = &state.domains.ui.state.tenfoot_detail;
            trail.push(format!("{:?}|{}", detail.focus_id, detail.scroll_y));
        }

        let ui = UserInterface::build(
            view_tenfoot_detail(&state),
            size,
            cache,
            &mut renderer,
        );
        let mut ui = ui;
        let mut text = RenderedText::default();
        ui.operate(&renderer, &mut text);
        let data = TenFootDetailData::from_state(&state);
        let detail = &state.domains.ui.state.tenfoot_detail;
        let mut windows = detail.panel_windows.iter().collect::<Vec<_>>();
        windows.sort_by_key(|(panel, _)| format!("{panel:?}"));
        let mut measures = detail
            .panel_measures
            .iter()
            .map(|(panel, m)| format!("{panel:?}:{}", m.height))
            .collect::<Vec<_>>();
        measures.sort();
        let digest_source = format!(
            "{:?}|{:?}|{}|{:?}|{:?}|{:?}|{:?}|{band_units}|{move_units}|{trail:?}",
            text.0,
            detail.focus_id,
            detail.scroll_y,
            windows,
            measures,
            data.actions
                .iter()
                .map(|spec| (spec.action, spec.activation.clone()))
                .collect::<Vec<_>>(),
            selectors::select_next_episode_for_series(&state, series_id),
        );
        let mut hasher = DefaultHasher::new();
        digest_source.hash(&mut hasher);
        println!("tenfoot-detail-profile view: {}", summarize(&mut view_ms));
        println!(
            "tenfoot-detail-profile view+layout: {}",
            summarize(&mut view_layout_ms)
        );
        println!(
            "tenfoot-detail-profile panel-band-measured: {}",
            summarize(&mut band_ms)
        );
        println!(
            "tenfoot-detail-profile dpad-move: {}",
            summarize(&mut move_ms)
        );
        println!(
            "tenfoot-detail-profile digest={:016x} texts={} focus={:?} scroll_y={}",
            hasher.finish(),
            text.0.len(),
            detail.focus_id,
            detail.scroll_y
        );
        if let Some(path) = std::env::var_os("FERREX_TENFOOT_DETAIL_DIGEST") {
            std::fs::write(path, digest_source).unwrap();
        }
    }

    fn reset_work_counts() {
        DETAIL_DATA_BUILDS.with(|count| count.set(0));
        DETAIL_PLAN_SOLVES.with(|count| count.set(0));
    }

    /// (data builds, plan solves) on this thread since the last reset.
    fn work_counts() -> (usize, usize) {
        (
            DETAIL_DATA_BUILDS.with(std::cell::Cell::get),
            DETAIL_PLAN_SOLVES.with(std::cell::Cell::get),
        )
    }

    /// `Debug` of the data with its hash collections split out, since two
    /// equal hash maps may iterate (and print) in different orders.
    fn comparable_detail(
        data: &TenFootDetailData,
    ) -> (
        String,
        HashMap<TenFootDetailPanelId, f32>,
        HashSet<TenFootDetailPanelId>,
    ) {
        let mut rest = data.clone();
        let heights = std::mem::take(&mut rest.native_panel_heights);
        let headings = std::mem::take(&mut rest.heading_reading_panels);
        (format!("{rest:?}"), heights, headings)
    }

    /// Number of units, then the kind of each action the task yields when
    /// driven without a runtime (`Pending` once it would wait on one).
    async fn eq_task(result: DomainUpdateResult) -> String {
        use futures::StreamExt;
        let units = result.task.units();
        let mut kinds = Vec::new();
        if let Some(mut stream) = iced_runtime::task::into_stream(result.task) {
            loop {
                let next = tokio::time::timeout(
                    std::time::Duration::from_secs(2),
                    stream.next(),
                )
                .await;
                match next {
                    Ok(Some(iced_runtime::Action::Output(message))) => {
                        kinds.push(message.name().to_string());
                    }
                    Ok(Some(iced_runtime::Action::Widget(_))) => {
                        kinds.push("Widget".to_string());
                    }
                    Ok(Some(_)) => kinds.push("OtherAction".to_string()),
                    Ok(None) => break,
                    Err(_) => {
                        kinds.push("Pending".to_string());
                        break;
                    }
                }
            }
        }
        format!("tasks={units}{kinds:?} events={}", result.events.len())
    }

    async fn eq_dpad(
        state: &mut State,
        lines: &mut Vec<String>,
        directions: &[SpatialDirection],
    ) {
        use crate::common::focus::SpatialAction;
        for direction in directions {
            let task =
                eq_task(crate::domains::ui::shell_ui::tenfoot::content_input(
                    state,
                    SpatialAction::Move(*direction),
                ))
                .await;
            lines.push(eq_line(state, &format!("D-pad {direction:?}"), &task));
            // A press that reached the header is recorded, then handed back.
            state.domains.ui.state.tenfoot_shell.header_focus = None;
        }
    }

    /// The reducer-visible detail state plus a digest of the data a view
    /// would render, with hash collections sorted and the fixture's UUID
    /// prefix shortened.
    fn eq_line(state: &State, label: &str, task: &str) -> String {
        fn sorted(mut lines: Vec<String>) -> Vec<String> {
            lines.sort();
            lines
        }
        let detail = &state.domains.ui.state.tenfoot_detail;
        let windows = sorted(
            detail
                .panel_windows
                .iter()
                .map(|(panel, start)| format!("{panel:?}={start}"))
                .collect(),
        );
        let positions = sorted(
            detail
                .panel_positions
                .iter()
                .map(|(panel, index)| format!("{panel:?}={index}"))
                .collect(),
        );
        let bands = sorted(
            detail
                .panel_measures
                .iter()
                .map(|(panel, measure)| format!("{panel:?}={measure:?}"))
                .collect(),
        );
        let mut data = TenFootDetailData::from_state(state);
        let heights = sorted(
            std::mem::take(&mut data.native_panel_heights)
                .into_iter()
                .map(|(panel, height)| format!("{panel:?}={height:?}"))
                .collect(),
        );
        let headings = sorted(
            std::mem::take(&mut data.heading_reading_panels)
                .into_iter()
                .map(|panel| format!("{panel:?}"))
                .collect(),
        );
        let data_text = format!("{data:?}|{heights:?}|{headings:?}");
        let data_hash =
            data_text
                .bytes()
                .fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
                    (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
                });
        format!(
            "{label}: {task} focus={:?} header={:?} scroll_y={:?} viewport_height={:?} openers={:?}/{:?}/{:?} title_context={:?} description={:?} title={:?} hero={:?} channel={:?} metadata={:?} bands={bands:?} windows={windows:?} positions={positions:?} native_heights={heights:?} heading_panels={headings:?} data={data_hash:016x}/{}",
            detail.focus_id,
            state.domains.ui.state.tenfoot_shell.header_focus,
            detail.scroll_y,
            detail.viewport_height,
            detail.channel_opener,
            detail.title_opener,
            detail.description_opener,
            detail.title_context_measure,
            detail.description_measure,
            detail.title_measure,
            detail.hero_measure,
            detail.channel_measure,
            detail.metadata_measure,
            data_text.len(),
        )
        .replace("00000000-0000-0000-0000-00", "")
    }

    /// One cumulative reducer walk over `series_detail_state(3, 8, 6)`; each
    /// step records the returned task and the resulting detail state.
    async fn eq_scenario() -> Vec<String> {
        let (mut state, series_id, _, _) =
            series_detail_state(3, 8, 6, false).await;
        let media = MediaID::Series(series_id);
        let witness = LayoutWitness::capture(&state).unwrap();
        let plan = tenfoot_detail_layout_plan(&state);
        let data = TenFootDetailData::from_state(&state);
        let width = plan.content_width.to_bits();
        let viewport_height = plan.viewport_height.to_bits();
        let scale = plan.scale.to_bits();
        let mut lines = vec![eq_line(&state, "initial", "-")];

        let _ = view_tenfoot_detail(&state);
        lines.push(eq_line(&state, "view", "-"));

        let revision =
            reading_revision(&state, &data, DetailReadingKind::Description);
        let task = eq_task(update_tenfoot_detail(
            &mut state,
            TenFootDetailMessage::ReadingMeasured {
                kind: DetailReadingKind::Description,
                media,
                width,
                viewport_height,
                scale,
                revision,
                height: 900.0,
                witness: witness.clone(),
            },
        ))
        .await;
        lines.push(eq_line(&state, "ReadingMeasured", &task));

        let task = eq_task(update_tenfoot_detail(
            &mut state,
            TenFootDetailMessage::TitleMeasured {
                media,
                width,
                viewport_height,
                scale,
                revision: title_revision(&data.title),
                height: 80.0,
                witness: witness.clone(),
            },
        ))
        .await;
        lines.push(eq_line(&state, "TitleMeasured", &task));

        let panel = data.panels[1].clone();
        let task = eq_task(update_tenfoot_detail(
            &mut state,
            TenFootDetailMessage::PanelBandMeasured {
                media,
                witness: witness.clone(),
                panel: panel.id.clone(),
                width,
                viewport_height,
                scale,
                caption_revision: panel_caption_revision(&panel),
                height: 640.0,
            },
        ))
        .await;
        lines.push(eq_line(&state, "PanelBandMeasured", &task));

        let task = eq_task(update_tenfoot_detail(
            &mut state,
            TenFootDetailMessage::PanelBandMeasured {
                media,
                witness: witness.clone(),
                panel: panel.id.clone(),
                width,
                viewport_height,
                scale,
                caption_revision: panel_caption_revision(&panel)
                    .wrapping_add(1),
                height: 10.0,
            },
        ))
        .await;
        lines.push(eq_line(&state, "rejected PanelBandMeasured", &task));

        let task = eq_task(update_tenfoot_detail(
            &mut state,
            TenFootDetailMessage::HeroMeasured {
                media,
                width,
                viewport_height,
                scale,
                height: 700.0,
                witness: witness.clone(),
            },
        ))
        .await;
        lines.push(eq_line(&state, "HeroMeasured", &task));

        let task = eq_task(update_tenfoot_detail(
            &mut state,
            TenFootDetailMessage::TitleMeasured {
                media,
                width,
                viewport_height,
                scale,
                revision: 0,
                height: f32::NAN,
                witness: witness.clone(),
            },
        ))
        .await;
        lines.push(eq_line(&state, "rejected TitleMeasured", &task));

        // D-pad walk through the rails and back up.
        use SpatialDirection::{Down, Left, Right, Up};
        eq_dpad(
            &mut state,
            &mut lines,
            &[
                Down, Right, Down, Right, Right, Left, Down, Left, Up, Up, Up,
                Up,
            ],
        )
        .await;

        let data = TenFootDetailData::from_state(&state);
        let item = |panel: usize, index: usize| {
            let panel = &data.panels[panel];
            TenFootDetailFocusId::PanelItem {
                panel: panel.id.clone(),
                item: panel.items[index.min(panel.items.len() - 1)].id(),
            }
        };
        let task = eq_task(update_tenfoot_detail(
            &mut state,
            TenFootDetailMessage::Focus(item(1, 5)),
        ))
        .await;
        lines.push(eq_line(&state, "Focus PanelItem", &task));
        eq_dpad(&mut state, &mut lines, &[Right, Right, Down, Left]).await;

        let task = eq_task(update_tenfoot_detail(
            &mut state,
            TenFootDetailMessage::Activate(item(0, 1)),
        ))
        .await;
        lines.push(eq_line(&state, "Activate PanelItem", &task));

        let task = eq_task(update_tenfoot_detail(
            &mut state,
            TenFootDetailMessage::Activate(TenFootDetailFocusId::Action(
                TenFootDetailAction::Primary,
            )),
        ))
        .await;
        lines.push(eq_line(&state, "Activate Primary", &task));

        // FocusHeader early return from an action while the title fits.
        let task = eq_task(update_tenfoot_detail(
            &mut state,
            TenFootDetailMessage::Focus(TenFootDetailFocusId::Action(
                TenFootDetailAction::Primary,
            )),
        ))
        .await;
        lines.push(eq_line(&state, "Focus Primary", &task));
        eq_dpad(&mut state, &mut lines, &[Up, Right, Up, Left]).await;

        // Channel controls for the followed series.
        state.domains.ui.state.channels.personal.follow_context = Some(
            crate::domains::ui::channels::authoring::personal::model::FollowContext {
                series_id,
                canonical_series_key: None,
            },
        );
        lines.push(eq_line(&state, "follow context", "-"));
        let plan = tenfoot_detail_layout_plan(&state);
        let task = eq_task(update_tenfoot_detail(
            &mut state,
            TenFootDetailMessage::Focus(TenFootDetailFocusId::ChannelControls(
                media,
            )),
        ))
        .await;
        lines.push(eq_line(&state, "Focus ChannelControls", &task));
        let task = eq_task(update_tenfoot_detail(
            &mut state,
            TenFootDetailMessage::ChannelMeasured {
                media,
                width: plan.content_width.to_bits(),
                scale: plan.scale.to_bits(),
                height: 180.0,
            },
        ))
        .await;
        lines.push(eq_line(&state, "ChannelMeasured", &task));
        let task = eq_task(update_tenfoot_detail(
            &mut state,
            TenFootDetailMessage::ChannelMeasured {
                media,
                width: plan.content_width.to_bits().wrapping_add(1),
                scale: plan.scale.to_bits(),
                height: 90.0,
            },
        ))
        .await;
        lines.push(eq_line(&state, "rejected ChannelMeasured", &task));
        eq_dpad(&mut state, &mut lines, &[Up, Down, Down, Up, Up, Up]).await;

        // A hero taller than the viewport pushes the channel controls below
        // it, so focusing them scrolls.
        let plan = tenfoot_detail_layout_plan(&state);
        let task = eq_task(update_tenfoot_detail(
            &mut state,
            TenFootDetailMessage::HeroMeasured {
                media,
                width: plan.content_width.to_bits(),
                viewport_height: plan.viewport_height.to_bits(),
                scale: plan.scale.to_bits(),
                height: 3_000.0,
                witness: witness.clone(),
            },
        ))
        .await;
        lines.push(eq_line(&state, "tall HeroMeasured", &task));
        let task = eq_task(update_tenfoot_detail(
            &mut state,
            TenFootDetailMessage::Focus(TenFootDetailFocusId::ChannelControls(
                media,
            )),
        ))
        .await;
        lines.push(eq_line(&state, "Focus ChannelControls (tall hero)", &task));
        eq_dpad(&mut state, &mut lines, &[Down, Up, Up, Down]).await;
        let task = eq_task(update_tenfoot_detail(
            &mut state,
            TenFootDetailMessage::Focus(TenFootDetailFocusId::Metadata(0)),
        ))
        .await;
        lines.push(eq_line(&state, "Focus Metadata(0)", &task));
        let task = eq_task(update_tenfoot_detail(
            &mut state,
            TenFootDetailMessage::Activate(TenFootDetailFocusId::Action(
                TenFootDetailAction::Save,
            )),
        ))
        .await;
        lines.push(eq_line(&state, "Activate Save", &task));

        // A title taller than one page: Up from Title(0) reaches the header.
        let plan = tenfoot_detail_layout_plan(&state);
        let task = eq_task(update_tenfoot_detail(
            &mut state,
            TenFootDetailMessage::TitleMeasured {
                media,
                width: plan.content_width.to_bits(),
                viewport_height: plan.viewport_height.to_bits(),
                scale: plan.scale.to_bits(),
                revision: title_revision(&data.title),
                height: 5_000.0,
                witness: witness.clone(),
            },
        ))
        .await;
        lines.push(eq_line(&state, "tall TitleMeasured", &task));
        let task = eq_task(update_tenfoot_detail(
            &mut state,
            TenFootDetailMessage::Focus(TenFootDetailFocusId::Title(0)),
        ))
        .await;
        lines.push(eq_line(&state, "Focus Title(0)", &task));
        eq_dpad(&mut state, &mut lines, &[Up, Down, Down, Up, Up, Up, Up])
            .await;
        let task = eq_task(update_tenfoot_detail(
            &mut state,
            TenFootDetailMessage::Focus(TenFootDetailFocusId::Action(
                TenFootDetailAction::Primary,
            )),
        ))
        .await;
        lines.push(eq_line(&state, "Focus Primary (tall title)", &task));
        eq_dpad(&mut state, &mut lines, &[Up, Up, Down, Left, Right]).await;
        lines
    }

    /// `eq_line` field markers, in order.
    const EQ_FIELDS: &[&str] = &[
        "focus",
        "header",
        "scroll_y",
        "viewport_height",
        "openers",
        "title_context",
        "description",
        "title",
        "hero",
        "channel",
        "metadata",
        "bands",
        "windows",
        "positions",
        "native_heights",
        "heading_panels",
        "data",
    ];

    /// Each `eq_line` reduced to its head plus the fields that changed since
    /// the previous line (every field on the first), so the goldens stay
    /// reviewable while still pinning every field of every step.
    fn eq_deltas(lines: &[String]) -> Vec<String> {
        let mut previous: Option<Vec<String>> = None;
        lines
            .iter()
            .map(|line| {
                let (head, mut rest) = line.split_once(" focus=").unwrap();
                let mut values = Vec::new();
                for key in &EQ_FIELDS[1..] {
                    let (value, tail) =
                        rest.split_once(&format!(" {key}=")).unwrap();
                    values.push(value.to_string());
                    rest = tail;
                }
                values.push(rest.to_string());
                let mut parts = vec![head.to_string()];
                for (index, (key, value)) in
                    EQ_FIELDS.iter().zip(&values).enumerate()
                {
                    if previous
                        .as_ref()
                        .is_none_or(|previous| previous[index] != *value)
                    {
                        parts.push(format!("{key}={value}"));
                    }
                }
                previous = Some(values);
                parts.join("; ")
            })
            .collect()
    }

    /// Full reducer trace after series-at-season navigation and scoped header
    /// actions. It pins task kinds, retained focus/windows and rejected stale
    /// measurements; the data digest covers what the native view renders.
    const EQ_SERIES_NAVIGATION_GOLDEN: &[&str] = &[
        r#"initial: -; focus=None; header=None; scroll_y=0.0; viewport_height=0.0; openers=None/None/None; title_context=None; description=None; title=None; hero=None; channel=None; metadata=None; bands=[]; windows=[]; positions=[]; native_heights=[]; heading_panels=[]; data=7902dd0ff7513244/10671"#,
        r#"view: -"#,
        r#"ReadingMeasured: tasks=1["Widget"] events=0; description=Some(DetailReadingMeasure { media: Series(SeriesID(5e00000000)), width: 1155399680, viewport_height: 1149698048, scale: 1065353216, revision: 1953662442589975733, height: 900.0 }); data=34bb877d5371a7f5/10673"#,
        r#"TitleMeasured: tasks=1["Widget"] events=0; title=Some((Series(SeriesID(5e00000000)), 1155399680, 1149698048, 1065353216, 16268011792599101783, 80.0)); data=4bb6f785b4b0c52b/10674"#,
        r#"PanelBandMeasured: tasks=0[] events=0; bands=["SeriesEpisodes(SeriesID(5e00000000))=PanelBandMeasure { width: 1155399680, viewport_height: 1149698048, scale: 1065353216, caption_revision: 5842541638972262166, height: 640.0 }"]; native_heights=["SeriesEpisodes(SeriesID(5e00000000))=640.0"]; data=bb2571bb7e561661/10744"#,
        r#"rejected PanelBandMeasured: tasks=0[] events=0"#,
        r#"HeroMeasured: tasks=1["Widget"] events=0; hero=Some((Series(SeriesID(5e00000000)), 1155399680, 1149698048, 1065353216, 700.0))"#,
        r#"rejected TitleMeasured: tasks=0[] events=0"#,
        r#"D-pad Down: tasks=0[] events=0; focus=Some(Description(0)); openers=None/None/Some(Primary); data=c6121d79855670f8/10753"#,
        r#"D-pad Right: tasks=0[] events=0"#,
        r#"D-pad Down: tasks=0[] events=0; focus=Some(PanelHeading { panel: SeriesSeasons(SeriesID(5e00000000)), item: Season(SeasonID(5e00010001)), part: Playback(PlaySeason) }); windows=["SeriesSeasons(SeriesID(5e00000000))=0"]; positions=["SeriesSeasons(SeriesID(5e00000000))=0"]"#,
        r#"D-pad Right: tasks=0[] events=0"#,
        r#"D-pad Right: tasks=0[] events=0"#,
        r#"D-pad Left: tasks=0[] events=0"#,
        r#"D-pad Down: tasks=0[] events=0; focus=Some(PanelItem { panel: SeriesSeasons(SeriesID(5e00000000)), item: Season(SeasonID(5e00010001)) })"#,
        r#"D-pad Left: tasks=0[] events=0"#,
        r#"D-pad Up: tasks=0[] events=0; focus=Some(PanelHeading { panel: SeriesSeasons(SeriesID(5e00000000)), item: Season(SeasonID(5e00010001)), part: Playback(PlaySeason) })"#,
        r#"D-pad Up: tasks=0[] events=0; focus=Some(Action(Primary))"#,
        r#"D-pad Up: tasks=0[] events=0; header=Some(Home)"#,
        r#"D-pad Up: tasks=0[] events=0"#,
        r#"Focus PanelItem: tasks=0[] events=0; focus=Some(PanelItem { panel: SeriesEpisodes(SeriesID(5e00000000)), item: Episode(EpisodeID(5e000203ee)) }); header=None; windows=["SeriesEpisodes(SeriesID(5e00000000))=0", "SeriesSeasons(SeriesID(5e00000000))=0"]; positions=["SeriesEpisodes(SeriesID(5e00000000))=5", "SeriesSeasons(SeriesID(5e00000000))=0"]"#,
        r#"D-pad Right: tasks=0[] events=0; focus=Some(PanelItem { panel: SeriesEpisodes(SeriesID(5e00000000)), item: Episode(EpisodeID(5e000203ef)) }); positions=["SeriesEpisodes(SeriesID(5e00000000))=6", "SeriesSeasons(SeriesID(5e00000000))=0"]"#,
        r#"D-pad Right: tasks=0[] events=0; focus=Some(PanelItem { panel: SeriesEpisodes(SeriesID(5e00000000)), item: Episode(EpisodeID(5e000203f0)) }); positions=["SeriesEpisodes(SeriesID(5e00000000))=7", "SeriesSeasons(SeriesID(5e00000000))=0"]"#,
        r#"D-pad Down: tasks=0[] events=0; focus=Some(PanelItem { panel: Credits(Series(SeriesID(5e00000000)), Cast), item: Credit("2:Character 2:0") }); windows=["Credits(Series(SeriesID(5e00000000)), Cast)=0", "SeriesEpisodes(SeriesID(5e00000000))=0", "SeriesSeasons(SeriesID(5e00000000))=0"]; positions=["Credits(Series(SeriesID(5e00000000)), Cast)=2", "SeriesEpisodes(SeriesID(5e00000000))=7", "SeriesSeasons(SeriesID(5e00000000))=0"]"#,
        r#"D-pad Left: tasks=0[] events=0; focus=Some(PanelItem { panel: Credits(Series(SeriesID(5e00000000)), Cast), item: Credit("1:Character 1:0") }); positions=["Credits(Series(SeriesID(5e00000000)), Cast)=1", "SeriesEpisodes(SeriesID(5e00000000))=7", "SeriesSeasons(SeriesID(5e00000000))=0"]"#,
        r#"Activate PanelItem: tasks=1["UI::ViewSeason"] events=0; focus=Some(PanelItem { panel: SeriesSeasons(SeriesID(5e00000000)), item: Season(SeasonID(5e00010002)) }); positions=["Credits(Series(SeriesID(5e00000000)), Cast)=1", "SeriesEpisodes(SeriesID(5e00000000))=7", "SeriesSeasons(SeriesID(5e00000000))=1"]"#,
        r#"Activate Primary: tasks=1["UI::PlaySeriesNextEpisode"] events=0; focus=Some(Action(Primary))"#,
        r#"Focus Primary: tasks=0[] events=0"#,
        r#"D-pad Up: tasks=0[] events=0; header=Some(Home)"#,
        r#"D-pad Right: tasks=0[] events=0; focus=Some(Action(Save)); header=None"#,
        r#"D-pad Up: tasks=0[] events=0; header=Some(Home)"#,
        r#"D-pad Left: tasks=0[] events=0; focus=Some(Action(Primary)); header=None"#,
        r#"follow context: -; data=f0a9f8a9a62ea46e/10809"#,
        r#"Focus ChannelControls: tasks=0[] events=0; focus=Some(ChannelControls(Series(SeriesID(5e00000000)))); openers=Some(Primary)/None/Some(Primary)"#,
        r#"ChannelMeasured: tasks=0[] events=0; channel=Some((Series(SeriesID(5e00000000)), 1155399680, 1065353216, 180.0)); data=b2b727854398cc61/10811"#,
        r#"rejected ChannelMeasured: tasks=0[] events=0"#,
        r#"D-pad Up: tasks=0[] events=0; focus=Some(Description(0))"#,
        r#"D-pad Down: tasks=0[] events=0; focus=Some(ChannelControls(Series(SeriesID(5e00000000))))"#,
        r#"D-pad Down: tasks=0[] events=0; focus=Some(PanelHeading { panel: SeriesSeasons(SeriesID(5e00000000)), item: Season(SeasonID(5e00010001)), part: Playback(PlaySeason) }); positions=["Credits(Series(SeriesID(5e00000000)), Cast)=1", "SeriesEpisodes(SeriesID(5e00000000))=7", "SeriesSeasons(SeriesID(5e00000000))=0"]"#,
        r#"D-pad Up: tasks=0[] events=0; focus=Some(ChannelControls(Series(SeriesID(5e00000000))))"#,
        r#"D-pad Up: tasks=0[] events=0; focus=Some(Description(0))"#,
        r#"D-pad Up: tasks=0[] events=0; focus=Some(Action(Primary))"#,
        r#"tall HeroMeasured: tasks=1["Widget"] events=0; hero=Some((Series(SeriesID(5e00000000)), 1155399680, 1149698048, 1065353216, 3000.0))"#,
        r#"Focus ChannelControls (tall hero): tasks=1["Widget"] events=0; focus=Some(ChannelControls(Series(SeriesID(5e00000000)))); scroll_y=2300.28"#,
        r#"D-pad Down: tasks=0[] events=0; focus=Some(PanelHeading { panel: SeriesSeasons(SeriesID(5e00000000)), item: Season(SeasonID(5e00010001)), part: Playback(PlaySeason) })"#,
        r#"D-pad Up: tasks=0[] events=0; focus=Some(ChannelControls(Series(SeriesID(5e00000000))))"#,
        r#"D-pad Up: tasks=0[] events=0; focus=Some(Description(0))"#,
        r#"D-pad Down: tasks=0[] events=0; focus=Some(ChannelControls(Series(SeriesID(5e00000000))))"#,
        r#"Focus Metadata(0): tasks=0[] events=0"#,
        r#"Activate Save: tasks=1["UI::CollectionSave"] events=0; focus=Some(Action(Save))"#,
        r#"tall TitleMeasured: tasks=1["Widget"] events=0; title=Some((Series(SeriesID(5e00000000)), 1155399680, 1149698048, 1065353216, 16268011792599101783, 5000.0)); data=6d6477ea90385e9c/10813"#,
        r#"Focus Title(0): tasks=0[] events=0; focus=Some(Title(0))"#,
        r#"D-pad Up: tasks=0[] events=0; header=Some(Home)"#,
        r#"D-pad Down: tasks=0[] events=0; focus=Some(Title(1)); header=None"#,
        r#"D-pad Down: tasks=0[] events=0; focus=Some(Title(2))"#,
        r#"D-pad Up: tasks=0[] events=0; focus=Some(Title(1))"#,
        r#"D-pad Up: tasks=0[] events=0; focus=Some(Title(0))"#,
        r#"D-pad Up: tasks=0[] events=0; header=Some(Home)"#,
        r#"D-pad Up: tasks=0[] events=0"#,
        r#"Focus Primary (tall title): tasks=0[] events=0; focus=Some(Action(Primary)); header=None"#,
        r#"D-pad Up: tasks=0[] events=0; focus=Some(Title(0)); openers=Some(Primary)/Some(Primary)/Some(Primary); data=55b0d5e09ea5bc7b/10822"#,
        r#"D-pad Up: tasks=0[] events=0; header=Some(Home)"#,
        r#"D-pad Down: tasks=0[] events=0; focus=Some(Title(1)); header=None"#,
        r#"D-pad Left: tasks=0[] events=0"#,
        r#"D-pad Right: tasks=0[] events=0"#,
    ];

    #[tokio::test]
    async fn detail_reducers_match_series_navigation_fixture() {
        let deltas = eq_deltas(&eq_scenario().await);
        for (index, (line, golden)) in
            deltas.iter().zip(EQ_SERIES_NAVIGATION_GOLDEN).enumerate()
        {
            assert_eq!(line, golden, "step {index}");
        }
        assert_eq!(deltas.len(), EQ_SERIES_NAVIGATION_GOLDEN.len());
    }

    #[tokio::test]
    async fn detail_reducers_build_data_and_solve_plan_once_per_message() {
        use crate::common::focus::SpatialAction;
        let (mut state, series_id, _, _) =
            series_detail_state(3, 8, 6, false).await;
        let media = MediaID::Series(series_id);
        let witness = LayoutWitness::capture(&state).unwrap();
        let plan = tenfoot_detail_layout_plan(&state);
        let data = TenFootDetailData::from_state(&state);
        let width = plan.content_width.to_bits();
        let viewport_height = plan.viewport_height.to_bits();
        let scale = plan.scale.to_bits();

        reset_work_counts();
        let _ = view_tenfoot_detail(&state);
        assert_eq!(work_counts(), (1, 1), "view");

        let revision =
            reading_revision(&state, &data, DetailReadingKind::Description);
        reset_work_counts();
        let _ = update_tenfoot_detail(
            &mut state,
            TenFootDetailMessage::ReadingMeasured {
                kind: DetailReadingKind::Description,
                media,
                width,
                viewport_height,
                scale,
                revision,
                height: 900.0,
                witness: witness.clone(),
            },
        );
        assert_eq!(work_counts(), (1, 1), "ReadingMeasured");
        assert!(
            state
                .domains
                .ui
                .state
                .tenfoot_detail
                .description_measure
                .as_ref()
                .is_some_and(|measure| measure.height == 900.0)
        );

        reset_work_counts();
        let _ = update_tenfoot_detail(
            &mut state,
            TenFootDetailMessage::TitleMeasured {
                media,
                width,
                viewport_height,
                scale,
                revision: title_revision(&data.title),
                height: 80.0,
                witness: witness.clone(),
            },
        );
        assert_eq!(work_counts(), (1, 1), "TitleMeasured");
        assert!(
            state
                .domains
                .ui
                .state
                .tenfoot_detail
                .title_measure
                .is_some_and(|(.., height)| height == 80.0)
        );

        let panel = data.panels[1].clone();
        reset_work_counts();
        let _ = update_tenfoot_detail(
            &mut state,
            TenFootDetailMessage::PanelBandMeasured {
                media,
                witness: witness.clone(),
                panel: panel.id.clone(),
                width,
                viewport_height,
                scale,
                caption_revision: panel_caption_revision(&panel),
                height: 640.0,
            },
        );
        assert_eq!(work_counts(), (1, 1), "PanelBandMeasured");
        assert_eq!(
            state.domains.ui.state.tenfoot_detail.panel_measures[&panel.id]
                .height,
            640.0
        );

        reset_work_counts();
        let _ = update_tenfoot_detail(
            &mut state,
            TenFootDetailMessage::HeroMeasured {
                media,
                width,
                viewport_height,
                scale,
                height: 700.0,
                witness: witness.clone(),
            },
        );
        // The stored hero height feeds the plan, so it is solved twice.
        assert_eq!(work_counts(), (1, 2), "HeroMeasured");
        assert!(state.domains.ui.state.tenfoot_detail.hero_measure.is_some());

        // A rejected measurement builds nothing.
        reset_work_counts();
        let _ = update_tenfoot_detail(
            &mut state,
            TenFootDetailMessage::TitleMeasured {
                media,
                width,
                viewport_height,
                scale,
                revision: 0,
                height: f32::NAN,
                witness: witness.clone(),
            },
        );
        assert_eq!(work_counts(), (0, 0), "rejected TitleMeasured");

        for direction in [
            SpatialDirection::Down,
            SpatialDirection::Right,
            SpatialDirection::Left,
            SpatialDirection::Up,
        ] {
            reset_work_counts();
            let _ = crate::domains::ui::shell_ui::tenfoot::content_input(
                &mut state,
                SpatialAction::Move(direction),
            );
            assert_eq!(work_counts(), (1, 1), "D-pad {direction:?}");
        }

        // Re-finishing a base after storing measurements equals a fresh build.
        let mut refinished = TenFootDetailData::build_base(&state);
        let plan = tenfoot_detail_layout_plan(&state);
        refinished.finish(&state, &plan);
        refinished.finish(&state, &plan);
        assert_eq!(
            comparable_detail(&refinished),
            comparable_detail(&TenFootDetailData::from_state(&state))
        );
        assert!(refinished.native_panel_heights.contains_key(&panel.id));

        // FocusHeader early return, which shares the D-pad's single frame:
        // Up from an action while the title fits, then Up from Title(0) once
        // the title needs pages. Each press builds one frame, leaves the
        // detail focus where it was and moves focus to the shared header.
        state.domains.ui.state.tenfoot_shell.header_focus = None;
        let primary =
            TenFootDetailFocusId::Action(TenFootDetailAction::Primary);
        let _ = update_tenfoot_detail(
            &mut state,
            TenFootDetailMessage::Focus(primary.clone()),
        );
        assert_eq!(TenFootDetailData::from_state(&state).title_pages(), 0);
        let plan = tenfoot_detail_layout_plan(&state);
        let tall_title = TenFootDetailMessage::TitleMeasured {
            media,
            width: plan.content_width.to_bits(),
            viewport_height: plan.viewport_height.to_bits(),
            scale: plan.scale.to_bits(),
            revision: title_revision(&data.title),
            height: 5_000.0,
            witness: witness.clone(),
        };
        for (label, focus) in [
            ("FocusHeader from action", primary),
            ("FocusHeader from Title(0)", TenFootDetailFocusId::Title(0)),
        ] {
            if focus == TenFootDetailFocusId::Title(0) {
                let _ = update_tenfoot_detail(&mut state, tall_title.clone());
                let _ = update_tenfoot_detail(
                    &mut state,
                    TenFootDetailMessage::Focus(focus.clone()),
                );
            }
            assert_eq!(
                state.domains.ui.state.tenfoot_detail.focus_id.as_ref(),
                Some(&focus),
                "{label}"
            );
            assert!(
                state.domains.ui.state.tenfoot_shell.header_focus.is_none()
            );
            reset_work_counts();
            let result = crate::domains::ui::shell_ui::tenfoot::content_input(
                &mut state,
                SpatialAction::Move(SpatialDirection::Up),
            );
            assert_eq!(work_counts(), (1, 1), "{label}");
            assert_eq!(result.task.units(), 0, "{label}");
            assert!(
                state.domains.ui.state.tenfoot_shell.header_focus.is_some(),
                "{label}"
            );
            assert_eq!(
                state.domains.ui.state.tenfoot_detail.focus_id.as_ref(),
                Some(&focus),
                "{label}"
            );
            state.domains.ui.state.tenfoot_shell.header_focus = None;
        }
    }

    /// D12 on the ten-foot season shelf: while the watch cache loads, Play
    /// waits; once its read failed with nothing cached, the shelf offers Play
    /// from beginning and Retry with Rust's status note as its notice.
    #[tokio::test]
    async fn season_shelf_shows_the_d12_note_when_progress_is_unavailable() {
        let (mut state, series_id, seasons, _) =
            series_detail_state(1, 4, 0, false).await;
        state.domains.ui.state.view =
            crate::domains::ui::types::ViewState::SeasonDetail {
                series_id,
                season_id: seasons[0],
            };
        state.domains.media.state.user_watch_state = None;
        state.domains.ui.state.watch_status_unavailable = false;
        let loading = TenFootDetailData::from_state(&state);
        assert_eq!(loading.actions[0].label, "Checking watch progress…");
        assert_eq!(loading.notice, None);

        state.domains.ui.state.watch_status_unavailable = true;
        let data = TenFootDetailData::from_state(&state);
        assert_eq!(data.actions[0].label, "Play from beginning");
        assert!(
            data.actions
                .iter()
                .any(|spec| spec.action == TenFootDetailAction::Retry)
        );
        assert_eq!(data.notice.as_deref(), Some("Saved position unavailable"));
    }

    #[tokio::test]
    async fn usability_series_season_gate_rejects_stale_selection() {
        use crate::domains::ui::{
            shell_ui::navigation, types::ViewState, views::detail::page,
        };
        use ferrex_core::player_prelude::UserWatchState;
        let (mut state, series_id, seasons, episodes) =
            series_detail_state_with_seasons(&[1, 0], 2, 0, false).await;
        state.domains.media.state.user_watch_state =
            Some(UserWatchState::new());
        navigation::stack(
            &mut state,
            &[ViewState::Library, ViewState::SeriesDetail { series_id }],
        );
        drop(navigation::open(
            &mut state,
            ViewState::SeasonDetail {
                series_id,
                season_id: seasons[1],
            },
            None,
        ));
        let data = TenFootDetailData::from_state(&state);
        assert!(
            !data
                .actions
                .iter()
                .any(|action| action.action == TenFootDetailAction::PlaySeason),
            "season controls belong beside the selector"
        );
        let panel = data
            .panels
            .iter()
            .find(|panel| {
                matches!(panel.id, TenFootDetailPanelId::SeriesSeasons(_))
            })
            .unwrap();
        let playback = panel.season_playback.as_ref().unwrap();
        let spec = playback
            .actions
            .iter()
            .find(|spec| spec.action == TenFootDetailAction::PlaySeason)
            .unwrap();
        assert_eq!(spec.label, "Play S0 E1");
        assert!(spec.source.is_some());
        let tap = SeasonPlaybackTap {
            focus: playback.focus(&panel.id, spec.action),
            gate: playback.gate,
        };
        assert_eq!(
            admitted_season_activation(&state, &data, &tap),
            Some(TenFootDetailActivation::PlayMedia(MediaID::Episode(
                episodes[2]
            )))
        );
        let wrong_site = SeasonPlaybackTap {
            gate: page::shown_gate(&state, page::DetailSite::TenFoot).unwrap(),
            ..tap.clone()
        };
        assert_eq!(
            admitted_season_activation(&state, &data, &wrong_site),
            None,
            "the series controller cannot admit a season action"
        );
        // Real navigation changes the concrete season while the old pointer receipt remains queued.
        drop(navigation::open(
            &mut state,
            ViewState::SeasonDetail {
                series_id,
                season_id: seasons[0],
            },
            None,
        ));
        let changed = TenFootDetailData::from_state(&state);
        assert!(!changed.contains_focus(&tap.focus));
        assert_eq!(admitted_season_activation(&state, &changed, &tap), None);
        // A stale keyboard focus cannot silently resolve to the newly selected season or hero action.
        state.domains.ui.state.tenfoot_detail.focus_id =
            Some(tap.focus.clone());
        let result = update_tenfoot_detail(
            &mut state,
            TenFootDetailMessage::ActivateFocused,
        );
        assert_eq!(eq_task(result).await, "tasks=0[] events=0");
    }

    #[tokio::test]
    async fn usability_series_season_gate_respects_readiness() {
        use crate::domains::ui::{shell_ui::navigation, types::ViewState};
        use ferrex_core::player_prelude::UserWatchState;
        let (mut state, series_id, _, _) =
            series_detail_state(1, 2, 0, false).await;
        navigation::stack(
            &mut state,
            &[ViewState::Library, ViewState::SeriesDetail { series_id }],
        );
        let loading = TenFootDetailData::from_state(&state);
        let panel = &loading.panels[0];
        assert!(panel.single_season_actions());
        let playback = panel.season_playback.as_ref().unwrap();
        assert!(playback.actions.iter().all(|spec| spec.activation == TenFootDetailActivation::Inspect), "unread progress cannot advertise an enabled start");
        state.domains.ui.state.watch_status_unavailable = true;
        let unavailable = TenFootDetailData::from_state(&state);
        let actions = &unavailable.panels[0]
            .season_playback
            .as_ref()
            .unwrap()
            .actions;
        let beginning = actions
            .iter()
            .find(|spec| spec.action == TenFootDetailAction::PlaySeason)
            .unwrap();
        assert_eq!(beginning.label, "Play from beginning");
        assert_eq!(beginning.subtitle, "Saved position unavailable");
        assert!(matches!(
            beginning.activation,
            TenFootDetailActivation::PlayMediaFromStart(_)
        ));
        assert!(
            actions
                .iter()
                .any(|spec| spec.action == TenFootDetailAction::Retry)
        );
        state.domains.ui.state.watch_status_unavailable = false;
        state.domains.media.state.user_watch_state =
            Some(UserWatchState::new());
        let ready = TenFootDetailData::from_state(&state);
        let panel = &ready.panels[0];
        let playback = panel.season_playback.as_ref().unwrap();
        let spec = playback
            .actions
            .iter()
            .find(|spec| spec.action == TenFootDetailAction::PlaySeason)
            .unwrap();
        let tap = SeasonPlaybackTap {
            focus: playback.focus(&panel.id, spec.action),
            gate: playback.gate,
        };
        assert!(admitted_season_activation(&state, &ready, &tap).is_some());
        // Simulate loss of network readiness without replacing the retained route.
        state.connection = Default::default();
        let offline = TenFootDetailData::from_state(&state);
        let playback = offline.panels[0].season_playback.as_ref().unwrap();
        assert!(
            playback.actions.iter().all(|spec| spec.activation
                == TenFootDetailActivation::Inspect
                && !spec.subtitle.is_empty())
        );
        assert_eq!(
            admitted_season_activation(&state, &offline, &tap),
            None,
            "a formerly ready pointer receipt is stale"
        );
    }

    #[tokio::test]
    async fn usability_series_season_controls_render_beside_selector_and_keep_focus()
     {
        use crate::domains::ui::{shell_ui::navigation, types::ViewState};
        use ferrex_core::player_prelude::UserWatchState;
        for (count, width, height, scale) in [
            (1, 1920.0, 1080.0, 1.0),
            (2, 1920.0, 1080.0, 1.0),
            (1, 960.0, 540.0, 3.0),
            (2, 960.0, 540.0, 3.0),
        ] {
            let (mut state, series_id, _, episodes) =
                series_detail_state(count, 2, 0, false).await;
            let mut watch = UserWatchState::new();
            watch.in_progress.insert(
                episodes[0].to_uuid(),
                ferrex_core::player_prelude::InProgressItem {
                    media_id: episodes[0].to_uuid(),
                    position: 6000.0,
                    duration: 12000.0,
                    last_watched: 1,
                },
            );
            state.domains.media.state.user_watch_state = Some(watch);
            state.window_size = iced::Size::new(width, height);
            state.domains.ui.state.size_provider =
                SizeProvider::new(ScalingContext::new().with_user_scale(scale));
            state.domains.ui.state.scaled_layout =
                ScaledLayout::new(scale, grid::EFFECTIVE_SPACING);
            navigation::stack(
                &mut state,
                &[ViewState::Library, ViewState::SeriesDetail { series_id }],
            );
            let data = TenFootDetailData::from_state(&state);
            let panel = &data.panels[0];
            let playback = panel.season_playback.as_ref().unwrap();
            let spec = playback
                .actions
                .iter()
                .find(|spec| spec.action == TenFootDetailAction::PlaySeason)
                .unwrap();
            let focus = playback.focus(&panel.id, spec.action);
            assert_eq!(
                data.entry_focus_for_panel_index(panel, 0),
                Some(focus.clone())
            );
            let down = data
                .move_focus(Some(&focus), SpatialDirection::Down, 4, 1)
                .unwrap();
            if count == 1 {
                assert!(!data.contains_focus(
                    &TenFootDetailFocusId::PanelItem {
                        panel: panel.id.clone(),
                        item: panel.items[0].id()
                    }
                ));
                assert!(data.contains_focus(&down));
                assert!(
                    matches!(
                        data.navigation_panel(Some(&down))
                            .map(|panel| &panel.id),
                        Some(TenFootDetailPanelId::SeriesEpisodes(_))
                    ),
                    "Down reaches the episode panel, including its constrained heading reading target"
                );
            } else {
                assert!(matches!(
                    down,
                    TenFootDetailFocusId::PanelItem {
                        panel: TenFootDetailPanelId::SeriesSeasons(_),
                        ..
                    }
                ));
                assert_eq!(
                    data.move_focus(Some(&down), SpatialDirection::Up, 4, 1),
                    Some(focus.clone())
                );
            }
            let plan = tenfoot_detail_layout_plan(&state);
            let mut native = iced_test::Simulator::with_size(
                iced::Settings::default(),
                iced::Size::new(plan.content_width, 8192.0),
                view_panel(
                    &state,
                    &state.domains.ui.state.tenfoot_detail,
                    panel,
                    Some(&focus),
                    &plan,
                    None,
                ),
            );
            let target = native.find(focus_reveal_id(&focus)).unwrap().bounds();
            let label = native.find(spec.label.as_str()).unwrap().bounds();
            assert!(
                target.height <= plan.available_height
                    && target.width <= plan.content_width,
                "the native season control must have a complete reveal target: {target:?}"
            );
            assert!(
                label.x >= target.x
                    && label.y >= target.y
                    && label.x + label.width <= target.x + target.width + 0.1
                    && label.y + label.height <= target.y + target.height + 0.1
            );
            if count == 1 {
                assert!(native.find("Select season").is_err());
            }
        }
    }

    #[tokio::test]
    async fn composed_season_playback_and_watch_controls_render_and_accept_shell_input()
     {
        use crate::{
            common::focus::SpatialAction,
            domains::ui::{
                shell_ui::{navigation, tenfoot as shell},
                types::ViewState,
            },
        };
        use ferrex_core::player_prelude::UserWatchState;
        use futures::StreamExt;

        for (count, width, height, scale) in [
            (1, 1920.0, 1080.0, 1.0),
            (1, 960.0, 540.0, 3.0),
            (2, 1920.0, 1080.0, 1.0),
        ] {
            let (mut state, series_id, seasons, _) =
                series_detail_state(count, 2, 0, false).await;
            state.domains.media.state.user_watch_state =
                Some(UserWatchState::new());
            state.window_size = iced::Size::new(width, height);
            state.domains.ui.state.size_provider =
                SizeProvider::new(ScalingContext::new().with_user_scale(scale));
            state.domains.ui.state.scaled_layout =
                ScaledLayout::new(scale, grid::EFFECTIVE_SPACING);
            navigation::stack(
                &mut state,
                &[ViewState::Library, ViewState::SeriesDetail { series_id }],
            );
            let data = TenFootDetailData::from_state(&state);
            let panel = &data.panels[0];
            let playback = panel.season_playback.as_ref().unwrap();
            let first = playback.actions.first().unwrap();
            let play_focus = playback.focus(&panel.id, first.action);
            let watch_focus = panel.season_watch_focus().unwrap();
            let tap = SeasonPlaybackTap {
                focus: play_focus.clone(),
                gate: playback.gate,
            };
            assert_eq!(playback.season, seasons[0]);
            assert!(admitted_season_activation(&state, &data, &tap).is_some());

            let plan = tenfoot_detail_layout_plan(&state);
            let mut native = iced_test::Simulator::with_size(
                iced::Settings::default(),
                iced::Size::new(plan.content_width, 8192.0),
                view_panel(
                    &state,
                    &state.domains.ui.state.tenfoot_detail,
                    panel,
                    Some(&play_focus),
                    &plan,
                    None,
                ),
            );
            let play_bounds = native
                .find(first.label.as_str())
                .unwrap()
                .visible_bounds()
                .unwrap();
            let watch_bounds = native
                .find("Watch season…")
                .unwrap()
                .visible_bounds()
                .unwrap();
            assert!(play_bounds.width > 0.0 && play_bounds.height > 0.0);
            assert!(watch_bounds.width > 0.0 && watch_bounds.height > 0.0);
            if count == 1 {
                assert!(native.find("Select season").is_err());
            }
            drop(native);

            drop(update_tenfoot_detail(
                &mut state,
                TenFootDetailMessage::Focus(play_focus),
            ));
            for _ in 0..playback.actions.len() {
                drop(shell::update(
                    &mut state,
                    shell::Message::Input(SpatialAction::Move(
                        SpatialDirection::Right,
                    )),
                ));
            }
            assert_eq!(
                state.domains.ui.state.tenfoot_detail.focus_id,
                Some(watch_focus.clone())
            );
            let result = shell::update(
                &mut state,
                shell::Message::Input(SpatialAction::Activate),
            );
            let mut output = iced_runtime::task::into_stream(result.task)
                .expect("Watch emits a scoped action");
            assert!(
                matches!(tokio::time::timeout(std::time::Duration::from_secs(2), output.next()).await.expect("Watch action completes"),
                Some(iced_runtime::Action::Output(DomainMessage::Ui(UiMessage::BulkWatch(
                    crate::domains::ui::bulk_watch::Message::Choose(MediaID::Season(id)))))) if id == seasons[0])
            );
            drop(output);
            drop(shell::update(
                &mut state,
                shell::Message::Input(SpatialAction::Move(
                    SpatialDirection::Left,
                )),
            ));
            assert_eq!(
                state.domains.ui.state.tenfoot_detail.focus_id,
                panel.playback_focus(playback.actions.len() - 1)
            );

            if count > 1 {
                drop(navigation::open(
                    &mut state,
                    ViewState::SeasonDetail {
                        series_id,
                        season_id: seasons[1],
                    },
                    None,
                ));
                let fresh = TenFootDetailData::from_state(&state);
                assert_eq!(fresh.panels[0].selected_season(), Some(seasons[1]));
                assert_eq!(
                    admitted_season_activation(&state, &fresh, &tap),
                    None
                );
                assert_eq!(fresh.activation_for_focus(&watch_focus), None);
                assert_eq!(
                    update_tenfoot_detail(
                        &mut state,
                        TenFootDetailMessage::Activate(watch_focus)
                    )
                    .task
                    .units(),
                    0
                );
            }
        }
    }

    #[tokio::test]
    async fn composed_partial_specials_keeps_its_own_playback_and_watch_actions()
     {
        use crate::domains::ui::{
            bulk_watch, shell_ui::navigation, types::ViewState,
        };
        use ferrex_core::player_prelude::{InProgressItem, UserWatchState};
        use ferrex_presentation::detail_page::{
            DetailActionKind, WatchKnowledge,
        };
        use futures::StreamExt;

        let (mut state, series, seasons, episodes) =
            series_detail_state_with_seasons(&[1, 0], 2, 0, false).await;
        let mut watch = UserWatchState::new();
        watch
            .completed
            .extend(episodes[..2].iter().map(|id| id.to_uuid()));
        watch.in_progress.insert(
            episodes[2].to_uuid(),
            InProgressItem {
                media_id: episodes[2].to_uuid(),
                position: 1.0,
                duration: 3600.0,
                last_watched: 1,
            },
        );
        state.domains.media.state.user_watch_state = Some(watch);
        assert!(matches!(
            crate::domains::ui::views::detail::page::series_watch(
                &state, series
            )
            .unwrap()
            .facts
            .knowledge,
            WatchKnowledge::Partial {
                watched: 2,
                total: 2,
                in_progress: 0
            }
        ));
        assert!(matches!(
            crate::domains::ui::views::detail::page::season_watch(
                &state, seasons[1]
            )
            .unwrap()
            .facts
            .knowledge,
            WatchKnowledge::Partial {
                watched: 0,
                total: 2,
                in_progress: 1
            }
        ));
        navigation::stack(
            &mut state,
            &[
                ViewState::Library,
                ViewState::SeriesDetail { series_id: series },
            ],
        );
        drop(navigation::open(
            &mut state,
            ViewState::SeasonDetail {
                series_id: series,
                season_id: seasons[1],
            },
            None,
        ));
        let data = TenFootDetailData::from_state(&state);
        let panel = &data.panels[0];
        let playback = panel.season_playback.as_ref().unwrap();
        assert_eq!(playback.season, seasons[1]);
        assert!(
            playback
                .actions
                .iter()
                .any(|action| action.action == TenFootDetailAction::PlaySeason
                    && action.activation != TenFootDetailActivation::Inspect)
        );
        assert!(
            playback
                .actions
                .iter()
                .all(|action| action.source != Some(DetailActionKind::Resume)),
            "short saved progress does not borrow a Resume action from the completed series"
        );
        let focus = panel.season_watch_focus().unwrap();
        let task = update_tenfoot_detail(
            &mut state,
            TenFootDetailMessage::Activate(focus),
        )
        .task;
        let mut output = iced_runtime::task::into_stream(task)
            .expect("Specials Watch emits its own scope");
        let Some(iced_runtime::Action::Output(DomainMessage::Ui(
            UiMessage::BulkWatch(message),
        ))) = output.next().await
        else {
            panic!("expected a scoped bulk action");
        };
        assert!(
            matches!(message, bulk_watch::Message::Choose(MediaID::Season(id)) if id == seasons[1])
        );
        drop(bulk_watch::update(&mut state, message));
        let mut native = iced_test::Simulator::with_size(
            iced::Settings::default(),
            state.window_size,
            bulk_watch::dialog(&state)
                .expect("the selected Specials actions are rendered"),
        );
        assert!(native.find("Mark season watched").is_ok());
        assert!(native.find("Mark season unwatched").is_ok());
    }

    #[tokio::test]
    async fn usability_series_navigation_retains_native_viewport() {
        use crate::domains::ui::{shell_ui::navigation, types::ViewState};
        use crate::state::InterfaceMode;
        use ferrex_presentation::navigation::{BackSource, series_selection};

        // Exercise the actual desktop adapter and repository lookup in both
        // native presentations, including the synchronous Restore side effect.
        for mode in [InterfaceMode::Desktop, InterfaceMode::TenFoot] {
            let (mut state, series_id, seasons, episodes) =
                series_detail_state(2, 3, 0, false).await;
            state.interface_mode = mode;
            navigation::stack(
                &mut state,
                &[ViewState::Library, ViewState::SeriesDetail { series_id }],
            );
            let series_frame = state.domains.ui.state.navigation.view().top.id;
            state
                .domains
                .ui
                .state
                .background_shader_state
                .set_vertical_scroll_px(731.0);
            state.domains.ui.state.tenfoot_detail.scroll_y = 731.0;

            drop(navigation::open(
                &mut state,
                ViewState::SeasonDetail {
                    series_id,
                    season_id: seasons[1],
                },
                None,
            ));
            assert_eq!(
                navigation::primary_scroll(&state).unwrap().1,
                731.0,
                "{mode:?}: season selection"
            );
            drop(navigation::open(
                &mut state,
                ViewState::EpisodeDetail {
                    episode_id: episodes[3],
                },
                None,
            ));
            for episode_id in [episodes[4], episodes[5]] {
                drop(navigation::open(
                    &mut state,
                    ViewState::EpisodeDetail { episode_id },
                    None,
                ));
                assert_eq!(state.domains.ui.state.navigation.view().depth, 3);
            }
            drop(navigation::back(&mut state, BackSource::System));
            let top = &state.domains.ui.state.navigation.view().top;
            assert_eq!(top.id, series_frame);
            let selection = series_selection(top).unwrap();
            assert_eq!(selection.season.0, seasons[1].to_uuid());
            assert_eq!(selection.episode.unwrap().0, episodes[5].to_uuid());
            assert_eq!(
                navigation::primary_scroll(&state).unwrap().1,
                731.0,
                "{mode:?}: Back from sibling"
            );
        }
    }

    #[tokio::test]
    async fn series_detail_episode_choice_matches_repository_selectors() {
        use ferrex_core::player_prelude::{InProgressItem, UserWatchState};
        let (mut state, series_id, _, episodes) =
            series_detail_state(3, 4, 0, true).await;
        let in_progress = |ids: &[EpisodeID]| {
            let mut watch = UserWatchState::new();
            for id in ids {
                watch.in_progress.insert(
                    id.to_uuid(),
                    InProgressItem {
                        media_id: id.to_uuid(),
                        position: 30.0,
                        duration: 1_200.0,
                        last_watched: 1,
                    },
                );
            }
            watch
        };
        let mut first_two_completed = UserWatchState::new();
        first_two_completed.completed.insert(episodes[0].to_uuid());
        first_two_completed.completed.insert(episodes[1].to_uuid());
        let mut all_completed = UserWatchState::new();
        all_completed
            .completed
            .extend(episodes.iter().map(|id| id.to_uuid()));
        let mut mixed = in_progress(&[episodes[9]]);
        mixed
            .completed
            .extend(episodes[..6].iter().map(|id| id.to_uuid()));
        let cases = [
            None,
            Some(first_two_completed),
            // Episodes 1 and 2 of each season share episode number 1.
            Some(in_progress(&[episodes[1], episodes[0]])),
            Some(in_progress(&[episodes[5]])),
            Some(mixed),
            Some(all_completed),
        ];
        for watch in cases {
            state.domains.media.state.user_watch_state = watch;
            let walk = SeriesEpisodeWalk::read(&state, series_id);
            let next =
                selectors::select_next_episode_for_series(&state, series_id);
            let first =
                selectors::select_first_episode_for_series(&state, series_id);
            assert_eq!(
                selectors::select_next_episode_from_ordered(
                    &state,
                    &walk.episodes
                ),
                next
            );
            assert_eq!(walk.episodes.first().map(|episode| episode.id), first);

            // D10-D12: the shelf shows the shared set for the next episode.
            let data = TenFootDetailData::from_state(&state);
            let primary = &data.actions[0];
            let start_over = data
                .actions
                .iter()
                .find(|spec| spec.action == TenFootDetailAction::StartOver)
                .map(|spec| spec.activation.clone());
            let next = next.unwrap();
            let progress = crate::domains::ui::views::detail::page::progress(
                &state,
                MediaID::Episode(next),
            );
            let resumable = matches!(
                ferrex_presentation::play_intent::start_choice(
                    &progress,
                    &crate::domains::ui::playback_ui::start::RESUME_POLICY,
                ),
                ferrex_presentation::play_intent::StartChoice::Resume { .. }
            );
            let all_watched = state
                .domains
                .media
                .state
                .user_watch_state
                .as_ref()
                .is_some_and(|watch| watch.completed.len() == episodes.len());
            if resumable {
                assert!(
                    primary.label.starts_with("Resume S")
                        && primary.label.ends_with(" · 0:30"),
                    "{}",
                    primary.label
                );
                assert_eq!(
                    primary.activation,
                    TenFootDetailActivation::PlaySeriesNextEpisode(series_id)
                );
            } else if all_watched {
                assert_eq!(primary.label, "Play S1 E1");
                assert_eq!(
                    primary.activation,
                    TenFootDetailActivation::PlayMediaFromStart(
                        MediaID::Episode(first.unwrap())
                    )
                );
            } else {
                assert!(
                    primary.label.starts_with("Play S"),
                    "{}",
                    primary.label
                );
            }
            assert_eq!(
                start_over,
                resumable.then(|| TenFootDetailActivation::PlayMediaFromStart(
                    MediaID::Episode(first.unwrap())
                ))
            );
        }
    }
}
