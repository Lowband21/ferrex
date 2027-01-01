use crate::{
    common::ui_utils::icon_text_with_size,
    domains::ui::{
        connections::credits::glass,
        messages::UiMessage,
        theme,
        views::components::primitives::{
            ControlRole, ControlState, ControlStyle, hint_tooltip,
        },
        views::virtual_carousel::{
            CarouselKey, CarouselRegistry, VirtualCarouselMessage,
            VirtualCarouselState,
        },
        widgets::image_for::{ImageFor, image_for},
        widgets::keyboard_action::{
            Ring, keyboard_action_with_id, media_action, media_card,
        },
    },
    infra::design_tokens::SizeProvider,
};

use super::{
    DetailAction, DetailActionRole, DetailArtAspect, DetailArtLayout,
    DetailArtwork, DetailBackdropControl, DetailCastSection, DetailColorIntent,
    DetailComposition, DetailEmptyState, DetailFact, DetailFactLayoutMode,
    DetailFactPanel, DetailLayoutPlan, DetailMediaRail, DetailMediaRailItem,
    DetailMetadataKind, DetailMetadataPill, DetailOverviewSection,
    DetailPageModel, DetailRailCardVariant, DetailRailKind, DetailRailMetrics,
    DetailRailScrollbarPolicy, DetailRelationshipRail, DetailSection,
    DetailSurfaceIntensityTokens, DetailTechnicalItem, DetailTechnicalSection,
    DetailTextAlignment, DetailTextOverflow, DetailTextRole, DetailTextStyle,
    DetailTone,
};
use ferrex_core::player_prelude::Priority;
use ferrex_model::ImageSize;
use ferrex_player_kit::{on_picture, picture, tone, word};
use iced::{
    Alignment, Background, Border, Color, Element, Length, Shadow, Size, Theme,
    Vector, alignment,
    widget::{
        Column, Row, Space, Stack, button, column, container, mouse_area, row,
        scrollable, text, text::Wrapping,
    },
};
use iced_aw::menu::{Item, Menu, MenuBar};
use lucide_icons::Icon;
use std::{f32::consts::FRAC_PI_2, ops::Range};

/// Semantic foreground surface families for Theater Plate detail stages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DetailForegroundSurface {
    StageField,
    ProjectionShelf,
    ControlShelf,
    RailBand,
    CastBand,
    FactRibbon,
    MetadataRibbon,
    TechnicalRibbon,
    EmptyState,
}

/// Resolved style tokens for a semantic foreground surface.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DetailForegroundSurfaceTokens {
    pub surface: DetailForegroundSurface,
    pub tone: DetailTone,
    pub intensity: f32,
    pub background: Color,
    pub edge: Color,
    pub text: Color,
    pub border_width: f32,
    pub radius: f32,
    pub shadow_blur: f32,
    pub padding_scale: f32,
}

/// Adapter for detail rails that should use an already-registered TV carousel.
#[derive(Debug, Clone, Copy)]
pub struct DetailRegisteredRailAdapter<'a> {
    pub key: &'a CarouselKey,
    pub carousel_state: &'a VirtualCarouselState,
}

pub fn registered_detail_rail_adapters<'a>(
    sections: &'a [DetailSection],
    registry: &'a CarouselRegistry,
) -> Vec<DetailRegisteredRailAdapter<'a>> {
    sections
        .iter()
        .filter_map(|section| match section {
            DetailSection::Cast(section) => {
                let key = section.carousel_key.as_ref()?;
                Some(DetailRegisteredRailAdapter {
                    key,
                    carousel_state: registry.get(key)?,
                })
            }
            DetailSection::RelationshipRail(rail) => {
                let key = rail.carousel_key.as_ref()?;
                Some(DetailRegisteredRailAdapter {
                    key,
                    carousel_state: registry.get(key)?,
                })
            }
            _ => None,
        })
        .collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum DetailActionSurfaceMode {
    Pressable,
    Disabled,
    Menu,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DetailStageSectionRenderState {
    pub surface: DetailForegroundSurface,
    pub empty: bool,
    pub full_width: bool,
}

#[derive(Debug, Clone, Copy, Default)]
struct DetailArtworkRenderOptions<'a> {
    desktop: bool,
    item_identity: Option<&'a str>,
    carousel_key: Option<&'a CarouselKey>,
    request_size: Option<ImageSize>,
    skip_request: bool,
    profile_name: Option<&'a str>,
    shader_title: Option<&'a str>,
    shader_meta: Option<&'a str>,
    shader_text_zone_height: Option<f32>,
}

/// A menu item's text: a disabled item adds its reason on a second line (I4).
fn menu_item_label(item: &super::DetailActionMenuItem) -> String {
    match &item.reason {
        Some(reason) => format!("{}\n{reason}", item.label),
        None => item.label.clone(),
    }
}

pub fn detail_action_surface_mode(
    action: &DetailAction,
) -> DetailActionSurfaceMode {
    if !action.menu_items.is_empty() {
        DetailActionSurfaceMode::Menu
    } else if action.on_press.is_none() {
        DetailActionSurfaceMode::Disabled
    } else {
        DetailActionSurfaceMode::Pressable
    }
}

pub fn detail_stage_section_render_state(
    section: &DetailSection,
) -> DetailStageSectionRenderState {
    let empty = match section {
        DetailSection::Overview(section) => section.body.trim().is_empty(),
        DetailSection::Facts(section) => section.facts.is_empty(),
        DetailSection::Cast(section) => section.members.is_empty(),
        DetailSection::Technical(section) => section.items.is_empty(),
        DetailSection::RelationshipRail(section) => section.items.is_empty(),
        DetailSection::Empty(_) => true,
    };
    let surface = if empty {
        DetailForegroundSurface::EmptyState
    } else {
        match section {
            DetailSection::Overview(_) => {
                DetailForegroundSurface::ProjectionShelf
            }
            DetailSection::Facts(_) => DetailForegroundSurface::FactRibbon,
            DetailSection::Cast(_) => DetailForegroundSurface::CastBand,
            DetailSection::Technical(_) => {
                DetailForegroundSurface::TechnicalRibbon
            }
            DetailSection::RelationshipRail(_) => {
                DetailForegroundSurface::RailBand
            }
            DetailSection::Empty(_) => DetailForegroundSurface::EmptyState,
        }
    };
    let full_width = matches!(
        section,
        DetailSection::Cast(_)
            | DetailSection::RelationshipRail(_)
            | DetailSection::Empty(_)
    );

    DetailStageSectionRenderState {
        surface,
        empty,
        full_width,
    }
}

pub fn detail_foreground_surface_tokens(
    plan: &DetailLayoutPlan,
    surface: DetailForegroundSurface,
    tone: DetailTone,
) -> DetailForegroundSurfaceTokens {
    let foreground = plan.foreground_stage(0.0);
    let intensity = surface_intensity(foreground.surface_intensity, surface)
        .clamp(0.0, 1.0);
    let accent = tone_accent_color(tone);
    let shade = |strength: f32| tone::well().scale_alpha(strength);
    let text = match tone {
        DetailTone::Muted => word::soft(),
        _ => word::text(),
    };

    let (
        mut background,
        edge,
        border_width,
        radius,
        shadow_blur,
        padding_scale,
    ) = match surface {
        DetailForegroundSurface::StageField => (
            shade(0.035 + intensity * 0.065),
            Color::TRANSPARENT,
            0.0,
            0.0,
            0.0,
            1.00,
        ),
        DetailForegroundSurface::ProjectionShelf => (
            shade(0.26 + intensity * 0.24),
            accent.scale_alpha(0.08),
            0.0,
            1.0,
            16.0 + intensity * 16.0,
            1.05,
        ),
        DetailForegroundSurface::ControlShelf => (
            shade(0.38 + intensity * 0.24),
            accent.scale_alpha(0.18),
            0.0,
            0.0,
            12.0 + intensity * 12.0,
            0.82,
        ),
        DetailForegroundSurface::RailBand => (
            shade(0.22 + intensity * 0.24),
            Color::from_rgba(1.0, 1.0, 1.0, 0.06),
            0.0,
            0.0,
            10.0 + intensity * 14.0,
            0.96,
        ),
        DetailForegroundSurface::CastBand => (
            shade(0.28 + intensity * 0.24),
            word::soft().scale_alpha(0.08),
            0.0,
            0.0,
            8.0 + intensity * 12.0,
            0.92,
        ),
        DetailForegroundSurface::FactRibbon => (
            shade(0.34 + intensity * 0.22),
            accent.scale_alpha(0.14),
            0.0,
            2.0,
            7.0 + intensity * 9.0,
            0.78,
        ),
        DetailForegroundSurface::MetadataRibbon => (
            Color::from_rgba(1.0, 1.0, 1.0, 0.07 + intensity * 0.07),
            Color::TRANSPARENT,
            0.0,
            2.0,
            0.0,
            0.58,
        ),
        DetailForegroundSurface::TechnicalRibbon => (
            shade(0.34 + intensity * 0.22),
            accent.scale_alpha(0.14),
            0.0,
            2.0,
            7.0 + intensity * 9.0,
            0.74,
        ),
        DetailForegroundSurface::EmptyState => (
            shade(0.28 + intensity * 0.18),
            Color::from_rgba(1.0, 1.0, 1.0, 0.06),
            0.0,
            0.0,
            5.0 + intensity * 7.0,
            1.00,
        ),
    };

    // Keep bright backdrop pixels outside the reading planes. The desktop
    // takes its own tones, whatever the artwork.
    if plan.composition != DetailComposition::TenFoot {
        background = match surface {
            // The view behind the page has it, see [`super::ground`].
            DetailForegroundSurface::StageField => Color::TRANSPARENT,
            DetailForegroundSurface::ProjectionShelf
            | DetailForegroundSurface::FactRibbon => {
                tone::panel().scale_alpha(0.96)
            }
            DetailForegroundSurface::ControlShelf => Color::TRANSPARENT,
            DetailForegroundSurface::MetadataRibbon => {
                tone::selected().scale_alpha(0.65)
            }
            _ => tone::raised().scale_alpha(0.96),
        };
    }

    DetailForegroundSurfaceTokens {
        surface,
        tone,
        intensity,
        background,
        edge,
        text,
        border_width,
        radius: if plan.composition == DetailComposition::TenFoot {
            radius
        } else {
            0.
        },
        // A long page can contain dozens of nested trays and list rows.
        // Keep the cast shadows on the TV stage, which has its own lighting.
        shadow_blur: if plan.composition == DetailComposition::TenFoot {
            shadow_blur
        } else {
            0.
        },
        // On the desktop the words of every panel start on the same line.
        padding_scale: match surface {
            _ if plan.composition == DetailComposition::TenFoot => {
                padding_scale
            }
            DetailForegroundSurface::ControlShelf => 0.,
            DetailForegroundSurface::MetadataRibbon => padding_scale,
            _ => 1.,
        },
    }
}

pub fn view_detail_stage(
    model: &DetailPageModel,
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
) -> Element<'static, UiMessage> {
    view_detail_stage_with_registered_rails(model, plan, sizes, &[])
}

pub fn view_detail_stage_with_registered_rails(
    model: &DetailPageModel,
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
    registered_rails: &[DetailRegisteredRailAdapter<'_>],
) -> Element<'static, UiMessage> {
    let mut body = Column::new()
        .spacing(plan.section_grid.gap)
        .width(Length::Fill)
        .max_width(plan.content_width);

    if let Some(empty) = model.empty_state.as_ref().filter(|_| model.is_empty())
    {
        body = body.push(view_empty_stage(empty, plan, sizes));
    } else {
        body = body.push(view_stage_hero(model, plan, sizes));
        if !model.parent_links.is_empty() {
            body = body.push(view_action_cluster(
                &model.parent_links,
                plan,
                sizes,
            ));
        }
        if let Some(selector) = &model.season_selector {
            body = body.push(view_season_selector(selector, plan, sizes));
        }
        if let Some(credit) = model.credits.as_ref() {
            use crate::domains::ui::connections::credits::stage;
            // Reading order follows the watch bar, including the episode
            // selector. One title introduces another before the file facts.
            for section in &model.sections {
                if matches!(
                    section,
                    DetailSection::RelationshipRail(_)
                        | DetailSection::Empty(_)
                ) {
                    body = body.push(view_stage_section(
                        section,
                        plan,
                        sizes,
                        registered_rails,
                    ));
                }
            }
            // Keep the suggestion and each carousel in its own slot.
            // Selecting a portrait adds content only below its row.
            let mut people = Column::new().width(Length::Fill);
            let mut opening = Column::new().width(Length::Fill);
            if let Some(title) = credit.title.as_deref() {
                opening = opening
                    .push(stage::rail(title, plan, sizes))
                    .push(Space::new().height(plan.section_grid.gap));
            }
            people = people.push(opening);
            let mut first = true;
            for section in &model.sections {
                if let DetailSection::Cast(cast) = section {
                    let mut group = column![view_stage_section(
                        section,
                        plan,
                        sizes,
                        registered_rails
                    )];
                    let chosen = credit
                        .person
                        .as_deref()
                        .filter(|_| cast.members.iter().any(|m| m.selected));
                    if let Some(person) = chosen {
                        group = group.push(stage::rail(person, plan, sizes));
                    }
                    if !first {
                        people = people
                            .push(Space::new().height(plan.section_grid.gap));
                    }
                    let mut pair = container(group).width(Length::Fill);
                    if let Some(person) = chosen {
                        pair = pair.id(person.pair())
                    }
                    people = people.push(pair);
                    first = false;
                }
            }
            body = body.push(people);
            for section in &model.sections {
                if matches!(
                    section,
                    DetailSection::Technical(_) | DetailSection::Facts(_)
                ) {
                    body = body.push(view_stage_section(
                        section,
                        plan,
                        sizes,
                        registered_rails,
                    ));
                }
            }
        } else {
            body = body.push(view_stage_sections(
                &model.sections,
                plan,
                sizes,
                registered_rails,
            ));
        }
    }

    if !model.backdrop_controls.is_empty() {
        body = body.push(view_backdrop_controls(
            &model.backdrop_controls,
            plan,
            sizes,
        ));
    }

    let stage = detail_foreground_surface_tokens(
        plan,
        DetailForegroundSurface::StageField,
        DetailTone::Neutral,
    );
    let cinematic = model.credits.is_some();
    let field: Element<'static, UiMessage> = if cinematic {
        // Even a page with very little metadata needs the full height of
        // its backdrop. A vertical scrollable gives its child no minimum.
        let anchor = model.credits.as_ref().map_or(0., |c| c.minimum_scroll);
        let minimum =
            (plan.available_height + anchor - 2. * plan.page_padding_y).max(0.);
        container(row![Space::new().width(0.).height(minimum), body])
            .max_width(plan.content_width)
            .into()
    } else {
        body.into()
    };
    container(field)
        .padding([plan.page_padding_y, plan.page_padding_x])
        .width(Length::Fill)
        .align_x(iced::alignment::Horizontal::Center)
        .style(move |theme| {
            let mut field = foreground_surface_style(stage)(theme);
            if cinematic {
                // Let the title keep the backdrop's colour. As it gives way
                // to other covers, lower the light behind the smaller type.
                let shade = iced::gradient::Linear::new(iced::Radians::PI)
                    .add_stop(0., tone::canvas().scale_alpha(0.72))
                    .add_stop(0.24, tone::canvas().scale_alpha(0.78))
                    .add_stop(0.57, tone::canvas().scale_alpha(0.94))
                    .add_stop(1., tone::canvas().scale_alpha(0.97));
                field.background = Some(Background::Gradient(shade.into()));
            }
            field
        })
        .into()
}

pub fn view_stage_hero(
    model: &DetailPageModel,
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
) -> Element<'static, UiMessage> {
    stage_hero(model, plan, sizes, model.credits.is_some())
}

/// Use the same foreground as the cinema page when the caller provides its
/// own full-window artwork, shade and relationship rows.
pub fn view_cinematic_hero(
    model: &DetailPageModel,
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
) -> Element<'static, UiMessage> {
    stage_hero(model, plan, sizes, true)
}

fn stage_hero(
    model: &DetailPageModel,
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
    cinematic: bool,
) -> Element<'static, UiMessage> {
    let art = view_hero_art(&model.hero_art, plan);
    let actions_below = stage_actions_below_hero(model, plan, sizes);
    let summary =
        view_stage_summary(model, plan, sizes, !actions_below, cinematic);

    let hero: Element<'static, UiMessage> = match plan.composition {
        DetailComposition::CompactPortrait => column![art, summary]
            .spacing(plan.hero_gap)
            .align_x(Alignment::Center)
            .width(Length::Fill)
            .into(),
        _ => row![art, summary]
            .spacing(plan.hero_gap)
            .align_y(
                if actions_below
                    || plan.composition == DetailComposition::CompactLandscape
                {
                    Alignment::Start
                } else if cinematic {
                    Alignment::Center
                } else {
                    Alignment::End
                },
            )
            .width(Length::Fill)
            .into(),
    };

    let hero = if actions_below {
        column![
            hero,
            view_page_actions(
                model,
                plan,
                sizes,
                stage_inner_width(plan, sizes),
                true
            ),
        ]
        .spacing(sizes.spacing.md)
        .width(Length::Fill)
        .into()
    } else {
        hero
    };

    if cinematic {
        let mut upper = column![hero].width(Length::Fill);
        if actions_below && let Some(overview) = hero_overview(model) {
            upper = upper.spacing(sizes.spacing.md).push(synopsis(
                overview,
                sizes,
                stage_inner_width(plan, sizes),
            ));
        }
        return container(upper)
            .padding([sizes.spacing.sm, 0.])
            .width(Length::Fill)
            .into();
    }

    let tokens = detail_foreground_surface_tokens(
        plan,
        DetailForegroundSurface::ProjectionShelf,
        DetailTone::Neutral,
    );
    let padding =
        stage_surface_padding(hero_surface_padding(plan, sizes), tokens);
    // Preserve the full contrast surface through the last possible line of
    // copy. Only expose the backdrop where there is no text or action.
    let end = (padding * 2.
        + plan.hero_art.width
        + plan.hero_gap
        + stage_summary_width(plan, sizes))
        / plan.content_width.max(1.);
    let fade = matches!(
        plan.composition,
        DetailComposition::BalancedDesktop | DetailComposition::CinematicWide
    ) && !actions_below
        && end < 0.93;
    container(hero)
        .padding(padding)
        .width(Length::Fill)
        .style(move |theme| {
            let mut style = foreground_surface_style(tokens)(theme);
            if fade {
                let color = tokens.background;
                let reveal = Color { a: 0., ..color };
                let gradient =
                    iced::gradient::Linear::new(iced::Radians::PI / 2.)
                        .add_stop(0., color)
                        .add_stop(end, color)
                        .add_stop(end + (1. - end) * 0.65, reveal)
                        .add_stop(1., reveal);
                style.background = Some(Background::Gradient(gradient.into()));
            }
            style
        })
        .into()
}

pub fn view_metadata_ribbons(
    metadata: &[DetailMetadataPill],
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
) -> Element<'static, UiMessage> {
    if metadata.is_empty() {
        return Space::new().into();
    }

    let style = plan.typography.role(DetailTextRole::Metadata);
    let mut ribbons =
        Row::new().spacing(plan.typography.metrics.metadata_pill_gap);
    for pill in metadata {
        let tokens = detail_foreground_surface_tokens(
            plan,
            DetailForegroundSurface::MetadataRibbon,
            pill.tone,
        );
        ribbons = ribbons.push(
            container(metadata_icon_label(
                &pill,
                styled_text(
                    pill.label.clone(),
                    style,
                    tone_text_color(pill.tone),
                    Length::Shrink,
                    false,
                ),
                sizes,
            ))
            .padding([
                sizes.spacing.xs * tokens.padding_scale,
                sizes.spacing.sm * tokens.padding_scale,
            ])
            .style(foreground_surface_style(tokens)),
        );
    }

    horizontal_scroller(
        ribbons,
        style.line_height_px() + plan.typography.metrics.metadata_spacing,
    )
}

fn view_control_shelf(
    actions: &[DetailAction],
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
) -> Element<'static, UiMessage> {
    if actions.is_empty() {
        return Space::new().into();
    }

    let content = view_action_cluster(actions, plan, sizes);
    let tokens = detail_foreground_surface_tokens(
        plan,
        DetailForegroundSurface::ControlShelf,
        DetailTone::Neutral,
    );
    container(content)
        .padding(stage_surface_padding(sizes.spacing.sm, tokens))
        .width(Length::Shrink)
        .style(foreground_surface_style(tokens))
        .into()
}

pub fn view_stage_sections(
    sections: &[DetailSection],
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
    registered_rails: &[DetailRegisteredRailAdapter<'_>],
) -> Element<'static, UiMessage> {
    if sections.is_empty() {
        return Space::new().into();
    }

    let columns = plan.section_grid.columns.max(1);
    let mut outer = Column::new().spacing(plan.section_grid.gap);
    let mut current: Vec<&DetailSection> = Vec::with_capacity(columns);

    for section in sections.iter() {
        let state = detail_stage_section_render_state(section);
        if state.full_width {
            if !current.is_empty() {
                outer = outer.push(view_stage_section_row(
                    &current,
                    plan,
                    sizes,
                    registered_rails,
                ));
                current.clear();
            }
            outer = outer.push(view_stage_section(
                section,
                plan,
                sizes,
                registered_rails,
            ));
            continue;
        }

        current.push(section);
        if current.len() == columns {
            outer = outer.push(view_stage_section_row(
                &current,
                plan,
                sizes,
                registered_rails,
            ));
            current.clear();
        }
    }

    if !current.is_empty() {
        outer = outer.push(view_stage_section_row(
            &current,
            plan,
            sizes,
            registered_rails,
        ));
    }

    outer.into()
}

fn view_stage_section_row(
    sections: &[&DetailSection],
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
    registered_rails: &[DetailRegisteredRailAdapter<'_>],
) -> Element<'static, UiMessage> {
    let matched_panel_height =
        matched_stage_overview_fact_panel_height(sections, plan, sizes);
    let mut row = Row::new()
        .spacing(plan.section_grid.gap)
        .align_y(Alignment::Start)
        .width(Length::Fill);

    for section in sections {
        row = row.push(view_stage_section_with_height(
            section,
            plan,
            sizes,
            registered_rails,
            matched_panel_height,
        ));
    }

    row.into()
}

fn matched_stage_overview_fact_panel_height(
    sections: &[&DetailSection],
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
) -> Option<f32> {
    if sections.len() < 2 {
        return None;
    }

    let row_columns = sections.len().max(1);
    let overview_height =
        sections.iter().find_map(|section| match section {
            DetailSection::Overview(section) => Some(
                stage_overview_panel_height(section, plan, sizes, row_columns),
            ),
            _ => None,
        });
    let fact_height = sections.iter().find_map(|section| match section {
        DetailSection::Facts(section) => {
            Some(stage_fact_panel_height(section, plan, sizes))
        }
        _ => None,
    });

    overview_height.zip(fact_height).map(|(overview, facts)| {
        overview.max(facts).max(plan.section_grid.panel_min_height)
    })
}

fn stage_overview_panel_height(
    section: &DetailOverviewSection,
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
    row_columns: usize,
) -> f32 {
    let body_style = plan.typography.overview_body;
    stage_surface_chrome_height(
        plan,
        sizes,
        DetailForegroundSurface::ProjectionShelf,
        DetailTone::Neutral,
    ) + estimated_text_height(
        &section.body,
        body_style,
        section_panel_body_width(plan, sizes, row_columns),
    )
}

fn stage_fact_panel_height(
    section: &DetailFactPanel,
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
) -> f32 {
    let tokens = detail_foreground_surface_tokens(
        plan,
        DetailForegroundSurface::FactRibbon,
        DetailTone::Neutral,
    );
    let item_padding = stage_surface_padding(sizes.spacing.xs, tokens);
    let row_count = section.facts.len();
    let row_spacing = sizes.spacing.xs * row_count.saturating_sub(1) as f32;

    stage_surface_chrome_height(
        plan,
        sizes,
        DetailForegroundSurface::FactRibbon,
        DetailTone::Neutral,
    ) + row_count as f32 * (fact_row_height(plan, sizes) + item_padding * 2.0)
        + row_spacing
}

fn stage_surface_chrome_height(
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
    surface: DetailForegroundSurface,
    tone: DetailTone,
) -> f32 {
    let tokens = detail_foreground_surface_tokens(plan, surface, tone);
    stage_surface_padding(sizes.spacing.md, tokens) * 2.0
        + text_budget_height(plan.typography.section_title)
        + sizes.spacing.sm
}

pub fn view_stage_section(
    section: &DetailSection,
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
    registered_rails: &[DetailRegisteredRailAdapter<'_>],
) -> Element<'static, UiMessage> {
    view_stage_section_with_height(section, plan, sizes, registered_rails, None)
}

fn view_stage_section_with_height(
    section: &DetailSection,
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
    registered_rails: &[DetailRegisteredRailAdapter<'_>],
    matched_panel_height: Option<f32>,
) -> Element<'static, UiMessage> {
    match section {
        DetailSection::Overview(section) => {
            let body_style = plan.typography.overview_body;
            view_projection_shelf_with_height(
                Some(&section.title),
                styled_text(
                    section.body.clone(),
                    body_style,
                    detail_text_color(body_style.color_intent),
                    Length::Fill,
                    false,
                ),
                plan,
                sizes,
                matched_panel_height,
            )
        }
        DetailSection::Facts(section) => view_fact_ribbon_with_height(
            section,
            plan,
            sizes,
            matched_panel_height,
        ),
        DetailSection::Cast(section) => {
            if let Some(key) = section.carousel_key.as_ref()
                && let Some(adapter) =
                    registered_rails.iter().find(|adapter| adapter.key == key)
            {
                return view_registered_cast_band(
                    section,
                    key.clone(),
                    adapter.carousel_state,
                    plan,
                    sizes,
                );
            }

            view_cast_band(section, plan, sizes)
        }
        DetailSection::Technical(section) => {
            view_technical_ribbon(section, plan, sizes)
        }
        DetailSection::RelationshipRail(section) => {
            if let Some(key) = section.carousel_key.as_ref()
                && let Some(adapter) =
                    registered_rails.iter().find(|adapter| adapter.key == key)
            {
                return view_registered_relationship_rail_deck(
                    section,
                    key.clone(),
                    adapter.carousel_state,
                    plan,
                    sizes,
                );
            }

            view_relationship_rail_deck(section, plan, sizes)
        }
        DetailSection::Empty(section) => view_empty_stage(section, plan, sizes),
    }
}

pub fn view_projection_shelf(
    title: Option<&str>,
    body: Element<'static, UiMessage>,
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
) -> Element<'static, UiMessage> {
    view_projection_shelf_with_height(title, body, plan, sizes, None)
}

fn view_projection_shelf_with_height(
    title: Option<&str>,
    body: Element<'static, UiMessage>,
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
    matched_panel_height: Option<f32>,
) -> Element<'static, UiMessage> {
    let tokens = detail_foreground_surface_tokens(
        plan,
        DetailForegroundSurface::ProjectionShelf,
        DetailTone::Neutral,
    );
    let mut content = Column::new().spacing(sizes.spacing.sm);
    if let Some(title) = title {
        content = content.push(
            text(title.to_string())
                .size(sizes.font.subtitle)
                .color(word::text()),
        );
    }
    content = content.push(body);

    container(content)
        .width(Length::Fill)
        .height(
            matched_panel_height
                .map(Length::Fixed)
                .unwrap_or(Length::Shrink),
        )
        .padding(stage_surface_padding(sizes.spacing.md, tokens))
        .clip(true)
        .style(foreground_surface_style(tokens))
        .into()
}

pub fn view_fact_ribbon(
    section: &DetailFactPanel,
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
) -> Element<'static, UiMessage> {
    view_fact_ribbon_with_height(section, plan, sizes, None)
}

fn view_fact_ribbon_with_height(
    section: &DetailFactPanel,
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
    matched_panel_height: Option<f32>,
) -> Element<'static, UiMessage> {
    if section.facts.is_empty() {
        return view_empty_stage_message(
            &section.title,
            "No facts are available for this title.",
            None,
            plan,
            sizes,
        );
    }

    let mut facts = Column::new().spacing(sizes.spacing.xs);
    for fact in &section.facts {
        let tokens = detail_foreground_surface_tokens(
            plan,
            DetailForegroundSurface::FactRibbon,
            fact.tone,
        );
        let row = container(view_fact(fact, plan, sizes));
        let margin = stage_surface_padding(sizes.spacing.xs, tokens);
        facts = facts.push(if plan.composition == DetailComposition::TenFoot {
            row.padding(margin).style(foreground_surface_style(tokens))
        } else {
            row.padding([margin, 0.])
        });
    }

    view_stage_surface_shell_with_height(
        &section.title,
        facts.into(),
        DetailForegroundSurface::FactRibbon,
        DetailTone::Neutral,
        plan,
        sizes,
        matched_panel_height,
    )
}

pub fn view_cast_band(
    section: &DetailCastSection,
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
) -> Element<'static, UiMessage> {
    let rail = section.to_media_rail();
    view_media_rail_deck(&rail, plan, sizes)
}

pub fn view_registered_cast_band(
    section: &DetailCastSection,
    key: CarouselKey,
    carousel_state: &VirtualCarouselState,
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
) -> Element<'static, UiMessage> {
    let rail = section.to_media_rail();
    if rail.is_empty() {
        return view_media_rail_deck(&rail, plan, sizes);
    }

    let metrics = deck_metrics(&rail, plan);
    let row = registered_media_rail_row(&rail, carousel_state, plan, sizes);
    view_stage_surface_shell(
        &rail.title,
        registered_horizontal_scroller(
            row,
            metrics.scroll_height,
            key,
            carousel_state,
            metrics,
        ),
        media_rail_surface(&rail),
        DetailTone::Neutral,
        plan,
        sizes,
    )
}

pub fn view_technical_ribbon(
    section: &DetailTechnicalSection,
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
) -> Element<'static, UiMessage> {
    if section.items.is_empty() {
        return view_empty_stage_message(
            &section.title,
            section
                .empty_message
                .as_deref()
                .unwrap_or("No technical metadata is available."),
            Some(Icon::Info),
            plan,
            sizes,
        );
    }

    let mut row = Row::new().spacing(sizes.spacing.sm);
    for item in &section.items {
        row = row.push(view_technical_item(item, sizes));
    }

    view_stage_surface_shell(
        &section.title,
        horizontal_scroller(
            row,
            plan.action_cluster.button_height + sizes.spacing.md,
        ),
        DetailForegroundSurface::TechnicalRibbon,
        DetailTone::Neutral,
        plan,
        sizes,
    )
}

pub fn view_relationship_rail_deck(
    section: &DetailRelationshipRail,
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
) -> Element<'static, UiMessage> {
    let rail = section.to_media_rail();
    view_media_rail_deck(&rail, plan, sizes)
}

pub fn view_registered_relationship_rail_deck(
    section: &DetailRelationshipRail,
    key: CarouselKey,
    carousel_state: &VirtualCarouselState,
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
) -> Element<'static, UiMessage> {
    let rail = section.to_media_rail();
    if rail.is_empty() {
        return view_media_rail_deck(&rail, plan, sizes);
    }

    let metrics = plan.rail.metrics_for(rail.card_variant);
    let row = registered_media_rail_row(&rail, carousel_state, plan, sizes);
    view_stage_surface_shell(
        &rail.title,
        registered_horizontal_scroller(
            row,
            metrics.scroll_height,
            key,
            carousel_state,
            metrics,
        ),
        media_rail_surface(&rail),
        DetailTone::Neutral,
        plan,
        sizes,
    )
}

fn view_media_rail_deck(
    rail: &DetailMediaRail,
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
) -> Element<'static, UiMessage> {
    if rail.is_empty() {
        return view_empty_stage_message(
            &rail.title,
            rail.empty_message
                .as_deref()
                .unwrap_or_else(|| media_rail_default_empty_message(rail.kind)),
            Some(media_rail_empty_icon(rail.kind)),
            plan,
            sizes,
        );
    }

    let metrics = deck_metrics(rail, plan);
    let mut row = Row::new().spacing(metrics.gap).align_y(Alignment::Start);
    for item in &rail.items {
        row = row.push(view_media_rail_item(
            rail,
            item,
            metrics,
            plan,
            sizes,
            Priority::Preload,
        ));
    }

    view_stage_surface_shell(
        &rail.title,
        media_rail_horizontal_scroller(
            row,
            metrics.scroll_height,
            metrics,
            rail,
        ),
        media_rail_surface(rail),
        DetailTone::Neutral,
        plan,
        sizes,
    )
}

fn media_rail_surface(rail: &DetailMediaRail) -> DetailForegroundSurface {
    match rail.kind {
        DetailRailKind::Cast => DetailForegroundSurface::CastBand,
        DetailRailKind::Seasons
        | DetailRailKind::Episodes
        | DetailRailKind::EpisodeSiblings
        | DetailRailKind::Related => DetailForegroundSurface::RailBand,
    }
}

fn media_rail_empty_icon(kind: DetailRailKind) -> Icon {
    match kind {
        DetailRailKind::Cast => Icon::Users,
        DetailRailKind::Seasons => Icon::Tv,
        DetailRailKind::Episodes | DetailRailKind::EpisodeSiblings => {
            Icon::Clapperboard
        }
        DetailRailKind::Related => Icon::Layers,
    }
}

fn media_rail_default_empty_message(kind: DetailRailKind) -> &'static str {
    match kind {
        DetailRailKind::Cast => "No cast information is available.",
        DetailRailKind::Seasons => "No seasons are available.",
        DetailRailKind::Episodes | DetailRailKind::EpisodeSiblings => {
            "No episodes are available."
        }
        DetailRailKind::Related => "No related titles are available.",
    }
}

pub fn view_empty_stage(
    empty: &DetailEmptyState,
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
) -> Element<'static, UiMessage> {
    view_empty_stage_message(
        &empty.title,
        &empty.message,
        empty.icon,
        plan,
        sizes,
    )
}

fn view_stage_summary(
    model: &DetailPageModel,
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
    include_actions: bool,
    cinematic: bool,
) -> Element<'static, UiMessage> {
    let summary_width = stage_summary_width(plan, sizes);
    let mut summary =
        Column::new().spacing(0).width(Length::Fixed(summary_width));

    if let Some(eyebrow) = &model.eyebrow {
        let style = role_style_for_measure(
            plan,
            DetailTextRole::HeroEyebrow,
            summary_width,
        );
        summary = push_title_block_role(
            summary,
            styled_text(
                eyebrow.clone(),
                style,
                detail_text_color(style.color_intent),
                Length::Fixed(style.measure),
                plan.composition == DetailComposition::TenFoot,
            ),
            style.spacing_after,
        );
    }

    let title =
        role_style_for_measure(plan, DetailTextRole::HeroTitle, summary_width);
    // Keep the full title readable at high UI scale. This page scrolls,
    // so wrapped names can claim as much height as they need.
    let mut label = text(model.title.clone())
        .size(title.size)
        .line_height(title.line_height)
        .color(detail_text_color(title.color_intent))
        .align_x(text_alignment(title.alignment))
        .width(title.measure)
        .wrapping(Wrapping::WordOrGlyph);
    if plan.composition != DetailComposition::TenFoot {
        label = label
            .font(iced::Font {
                weight: iced::font::Weight::Semibold,
                ..iced::Font::with_name("Inter")
            })
            .shaping(text::Shaping::Advanced);
    }
    summary = push_title_block_role(summary, label.into(), title.spacing_after);

    if let Some(subtitle) = &model.subtitle {
        let style = role_style_for_measure(
            plan,
            DetailTextRole::HeroSubtitle,
            summary_width,
        );
        summary = push_title_block_role(
            summary,
            styled_text(
                subtitle.clone(),
                style,
                detail_text_color(style.color_intent),
                Length::Fixed(style.measure),
                plan.composition == DetailComposition::TenFoot,
            ),
            style.spacing_after,
        );
    }

    if !model.metadata.is_empty() {
        let style = role_style_for_measure(
            plan,
            DetailTextRole::Metadata,
            summary_width,
        );
        summary = push_title_block_role(
            summary,
            view_metadata_ribbons(&model.metadata, plan, sizes),
            style.spacing_after,
        );
    }

    if include_actions && !model.actions.is_empty() {
        summary = summary.push(view_page_actions(
            model,
            plan,
            sizes,
            summary_width,
            true,
        ));
    }

    if include_actions
        && cinematic
        && let Some(overview) = hero_overview(model)
    {
        summary = summary
            .push(Space::new().height(sizes.spacing.md))
            .push(synopsis(overview, sizes, summary_width));
    }

    container(summary)
        .width(Length::Fixed(summary_width))
        .align_x(horizontal_alignment(plan.typography.metrics.hero_alignment))
        .into()
}

fn synopsis(
    copy: &str,
    sizes: &SizeProvider,
    width: f32,
) -> Element<'static, UiMessage> {
    text(copy.to_owned())
        .shaping(text::Shaping::Advanced)
        .wrapping(Wrapping::WordOrGlyph)
        .size(sizes.font.body)
        .width(width)
        .color(word::text())
        .into()
}

fn hero_surface_padding(plan: &DetailLayoutPlan, sizes: &SizeProvider) -> f32 {
    if matches!(
        plan.composition,
        DetailComposition::CompactLandscape
            | DetailComposition::CompactPortrait
    ) {
        sizes.spacing.md
    } else {
        sizes.spacing.lg
    }
}

fn stage_inner_width(plan: &DetailLayoutPlan, sizes: &SizeProvider) -> f32 {
    let shelf_padding = stage_surface_padding(
        hero_surface_padding(plan, sizes),
        detail_foreground_surface_tokens(
            plan,
            DetailForegroundSurface::ProjectionShelf,
            DetailTone::Neutral,
        ),
    );
    (plan.content_width - shelf_padding * 2.0).max(1.0)
}

fn stage_summary_width(plan: &DetailLayoutPlan, sizes: &SizeProvider) -> f32 {
    let inner_width = stage_inner_width(plan, sizes);
    let available = match plan.composition {
        DetailComposition::CompactPortrait => inner_width,
        _ => (inner_width - plan.hero_art.width - plan.hero_gap).max(1.0),
    };

    plan.typography
        .metrics
        .hero_copy_width
        .min(available)
        .max(1.0)
}

fn stage_actions_below_hero(
    model: &DetailPageModel,
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
) -> bool {
    if plan.composition == DetailComposition::CompactPortrait {
        return false;
    }
    let required = model
        .actions
        .iter()
        .map(|action| action_width(action, plan))
        .sum::<f32>()
        + plan.action_cluster.gap
            * model.actions.len().saturating_sub(1) as f32;
    required > action_row_width_beside(plan, sizes)
}

/// Kept clear around a row of controls ([`view_control_shelf`]).
fn control_shelf_padding(plan: &DetailLayoutPlan, sizes: &SizeProvider) -> f32 {
    stage_surface_padding(
        sizes.spacing.sm,
        detail_foreground_surface_tokens(
            plan,
            DetailForegroundSurface::ControlShelf,
            DetailTone::Neutral,
        ),
    )
}

/// The widest a page's row of controls can be: under its artwork, where it goes
/// when it does not fit beside it.
pub(super) fn action_row_width(
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
) -> f32 {
    let width = match plan.composition {
        DetailComposition::CompactPortrait => stage_summary_width(plan, sizes),
        _ => stage_inner_width(plan, sizes),
    };
    (width - 2.0 * control_shelf_padding(plan, sizes)).max(1.0)
}

/// The widest it can be beside the artwork.
pub(super) fn action_row_width_beside(
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
) -> f32 {
    let width = stage_summary_width(plan, sizes);
    (width - 2.0 * control_shelf_padding(plan, sizes)).max(1.0)
}

/// What More takes of the row.
pub(super) fn menu_width(plan: &DetailLayoutPlan) -> f32 {
    (96.0 * plan.scale).min(plan.action_cluster.button_width)
}

pub(super) fn action_width(
    action: &DetailAction,
    plan: &DetailLayoutPlan,
) -> f32 {
    if plan.composition == DetailComposition::TenFoot {
        return plan.action_cluster.button_width;
    }
    // Leave space for an episode and its timestamp or a line of status
    // text. On narrow screens the entire label can still wrap.
    let extended = |width: f32| {
        (width * plan.scale)
            .min(plan.content_width * 0.5)
            .max(plan.action_cluster.button_width)
    };
    if action.subtitle.is_some() {
        return extended(344.);
    }
    let label_length = action.label.chars().count();
    if action.icon.is_some() && label_length > 16 {
        return extended(224.);
    }
    if action.narrow {
        return menu_width(plan);
    }
    // A ten-character label plus its leading icon can wrap even at 1×.
    let desired =
        if label_length <= 10 && (action.icon.is_none() || label_length < 10) {
            132.0 * plan.scale
        } else {
            plan.action_cluster.button_width
        };
    desired.min(plan.action_cluster.button_width)
}

fn view_page_actions(
    model: &DetailPageModel,
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
    width: f32,
    on_surface: bool,
) -> Element<'static, UiMessage> {
    let render = |actions: &[DetailAction]| {
        if on_surface {
            view_control_shelf(actions, plan, sizes)
        } else {
            view_action_cluster(actions, plan, sizes)
        }
    };
    let (label, status) = if let Some(context) = &model.action_context {
        (context.label.as_ref(), context.status.as_ref())
    } else if let Some(title) = model.action_heading.as_ref() {
        (Some(title), None)
    } else {
        return render(&model.actions);
    };
    let mut words = Column::new().spacing(sizes.spacing.xs).width(Length::Fill);
    for (copy, role) in [
        (label, DetailTextRole::ActionLabel),
        (status, DetailTextRole::ActionSubtitle),
    ] {
        if let Some(copy) = copy {
            let mut style = role_style_for_measure(plan, role, width);
            style.overflow = DetailTextOverflow::Wrap;
            style.alignment = DetailTextAlignment::Start;
            words = words.push(styled_text(
                copy.clone(),
                style,
                detail_text_color(style.color_intent),
                Length::Fill,
                false,
            ));
        }
    }
    // The actions stay the second child, with or without words above them, so
    // the keyboard stays on them.
    if label.is_some() || status.is_some() {
        words = words.padding(iced::Padding::ZERO.bottom(sizes.spacing.md));
    }
    column![words, render(&model.actions)]
        .width(Length::Fixed(width))
        .into()
}

fn role_style_for_measure(
    plan: &DetailLayoutPlan,
    role: DetailTextRole,
    measure: f32,
) -> DetailTextStyle {
    let mut style = plan.typography.role(role);
    style.measure = style.measure.min(measure.max(1.0)).max(1.0);
    style
}

fn view_stage_surface_shell(
    title: &str,
    body: Element<'static, UiMessage>,
    surface: DetailForegroundSurface,
    tone: DetailTone,
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
) -> Element<'static, UiMessage> {
    view_stage_surface_shell_with_height(
        title, body, surface, tone, plan, sizes, None,
    )
}

fn view_stage_surface_shell_with_height(
    title: &str,
    body: Element<'static, UiMessage>,
    surface: DetailForegroundSurface,
    tone: DetailTone,
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
    matched_panel_height: Option<f32>,
) -> Element<'static, UiMessage> {
    let tokens = detail_foreground_surface_tokens(plan, surface, tone);
    let label = text(title.to_string())
        .size(sizes.font.subtitle)
        .color(word::text());
    let title: Element<'static, UiMessage> =
        if surface == DetailForegroundSurface::CastBand {
            glass::heading(
                label.font(ferrex_player_kit::Kit::font(
                    iced::font::Weight::Semibold,
                )),
                plan.scale,
            )
        } else {
            label.into()
        };
    let content = Column::new()
        .spacing(sizes.spacing.sm)
        .push(title)
        .push(body);

    if plan.composition != DetailComposition::TenFoot
        && matched_panel_height.is_none()
        && matches!(
            surface,
            DetailForegroundSurface::CastBand
                | DetailForegroundSurface::FactRibbon
                | DetailForegroundSurface::TechnicalRibbon
        )
    {
        return container(content)
            .width(Length::Fill)
            .padding([sizes.spacing.xs, 0.])
            .into();
    }

    container(content)
        .width(Length::Fill)
        .height(
            matched_panel_height
                .map(Length::Fixed)
                .unwrap_or(Length::Shrink),
        )
        .padding(stage_surface_padding(sizes.spacing.md, tokens))
        .clip(true)
        .style(foreground_surface_style(tokens))
        .into()
}

fn view_empty_stage_message(
    title: &str,
    message: &str,
    icon: Option<Icon>,
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
) -> Element<'static, UiMessage> {
    let tokens = detail_foreground_surface_tokens(
        plan,
        DetailForegroundSurface::EmptyState,
        DetailTone::Muted,
    );
    let mut content = Column::new()
        .spacing(sizes.spacing.sm)
        .align_x(Alignment::Center);

    if let Some(icon) = icon {
        content = content
            .push(icon_text_with_size(icon, sizes.icon.xl).color(word::soft()));
    }

    content = content
        .push(
            text(title.to_string())
                .size(sizes.font.title)
                .color(word::text()),
        )
        .push(
            text(message.to_string())
                .size(sizes.font.body)
                .color(word::soft()),
        );

    container(content)
        .width(Length::Fill)
        .padding(stage_surface_padding(sizes.spacing.xl, tokens))
        .align_x(iced::alignment::Horizontal::Center)
        .style(foreground_surface_style(tokens))
        .into()
}

fn stage_surface_padding(
    base: f32,
    tokens: DetailForegroundSurfaceTokens,
) -> f32 {
    (base * tokens.padding_scale).max(0.0)
}

fn surface_intensity(
    tokens: DetailSurfaceIntensityTokens,
    surface: DetailForegroundSurface,
) -> f32 {
    match surface {
        DetailForegroundSurface::StageField => tokens.stage,
        DetailForegroundSurface::ProjectionShelf => tokens.readable_copy_lobe,
        DetailForegroundSurface::ControlShelf => tokens.control_shelf,
        DetailForegroundSurface::RailBand
        | DetailForegroundSurface::CastBand => tokens.rail_deck,
        DetailForegroundSurface::FactRibbon
        | DetailForegroundSurface::TechnicalRibbon
        | DetailForegroundSurface::EmptyState => tokens.section_band,
        DetailForegroundSurface::MetadataRibbon => tokens.readable_copy_lobe,
    }
}

fn tone_accent_color(tone: DetailTone) -> Color {
    match tone {
        DetailTone::Neutral | DetailTone::Muted => tone::seam_strong(),
        DetailTone::Accent => theme::design_accent(),
        DetailTone::Success => word::good(),
        DetailTone::Warning => word::attention(),
        DetailTone::Danger => word::danger(),
    }
}

fn foreground_surface_style(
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
                color: Color::from_rgba(0.0, 0.0, 0.0, 0.24),
                offset: Vector::new(0.0, tokens.shadow_blur * 0.10),
                blur_radius: tokens.shadow_blur,
            }
        } else {
            Shadow::default()
        },
        snap: false,
    }
}

/// Render the hero block shared by desktop, compact, cinematic, and ten-foot
/// detail pages.
pub fn view_detail_hero(
    model: &DetailPageModel,
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
) -> Element<'static, UiMessage> {
    let art = view_hero_art(&model.hero_art, plan);
    let summary = view_title_block(model, plan, sizes);

    let hero: Element<'static, UiMessage> = match plan.composition {
        DetailComposition::CompactPortrait => column![art, summary]
            .spacing(plan.hero_gap)
            .align_x(Alignment::Center)
            .width(Length::Fill)
            .into(),
        _ => row![art, summary]
            .spacing(plan.hero_gap)
            .align_y(Alignment::End)
            .width(Length::Fill)
            .into(),
    };

    container(hero)
        .padding(sizes.spacing.lg)
        .width(Length::Fill)
        .into()
}

pub fn view_hero_art(
    artwork: &DetailArtwork,
    plan: &DetailLayoutPlan,
) -> Element<'static, UiMessage> {
    let art = view_artwork(
        artwork,
        plan.hero_art,
        Priority::Visible,
        Length::Fixed(plan.hero_art.width),
        Length::Fixed(plan.hero_art.height),
        DetailArtworkRenderOptions {
            desktop: plan.composition != DetailComposition::TenFoot,
            ..Default::default()
        },
    );
    let front = match artwork {
        DetailArtwork::Poster {
            face, rotation_y, ..
        } => {
            !matches!(
                face,
                Some(crate::infra::shader_widgets::poster::PosterFace::Back)
            ) && rotation_y.is_none_or(|angle| angle.abs() < 0.001)
        }
        DetailArtwork::Still { .. } => true,
        _ => false,
    };
    if front {
        let poster = media_action(
            crate::domains::ui::connections::detail_art(art),
            crate::domains::ui::connections::Message::Start.into(),
            plan.scale,
            "detail-poster",
        );
        hint_tooltip(
            poster,
            text("More connections").size(14. * plan.scale),
            iced::widget::tooltip::Position::Bottom,
            plan.scale,
        )
        .into()
    } else {
        art
    }
}

pub fn view_metadata_pills(
    metadata: &[DetailMetadataPill],
    sizes: &SizeProvider,
) -> Element<'static, UiMessage> {
    let mut row = Row::new()
        .spacing(sizes.spacing.sm)
        .align_y(Alignment::Center);
    let groups = metadata_render_groups(metadata);

    if !groups.inline_labels.is_empty() {
        row = row.push(
            text(groups.inline_labels.join(" • "))
                .size(sizes.font.small)
                .line_height(1.18)
                .wrapping(Wrapping::None)
                .color(word::soft()),
        );
    }

    for chip in groups.chips {
        row = row.push(
            container(metadata_icon_label(
                &chip,
                text(chip.label.clone())
                    .size(sizes.font.small)
                    .line_height(1.18)
                    .wrapping(Wrapping::None)
                    .color(tone_text_color(chip.tone))
                    .into(),
                sizes,
            ))
            .padding([sizes.spacing.xs, sizes.spacing.sm])
            .style(pill_style(chip.tone)),
        );
    }

    horizontal_scroller(row, sizes.font.small * 1.18 + sizes.spacing.lg)
}

fn view_metadata_group_for_plan(
    metadata: &[DetailMetadataPill],
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
) -> Element<'static, UiMessage> {
    let style = plan.typography.metadata;
    let mut row = Row::new()
        .spacing(plan.typography.metrics.metadata_pill_gap)
        .align_y(Alignment::Center);
    let groups = metadata_render_groups(metadata);

    if !groups.inline_labels.is_empty() {
        row = row.push(
            text(groups.inline_labels.join(" • "))
                .size(style.size)
                .line_height(style.line_height)
                .wrapping(Wrapping::None)
                .align_x(text_alignment(style.alignment))
                .color(detail_text_color(style.color_intent)),
        );
    }

    for chip in groups.chips {
        row = row.push(
            container(metadata_icon_label(
                &chip,
                text(chip.label.clone())
                    .size(style.size)
                    .line_height(style.line_height)
                    .wrapping(Wrapping::None)
                    .color(tone_text_color(chip.tone))
                    .into(),
                sizes,
            ))
            .padding([
                (plan.typography.metrics.metadata_spacing * 0.5)
                    .max(sizes.spacing.xs),
                sizes.spacing.sm,
            ])
            .style(pill_style(chip.tone)),
        );
    }

    horizontal_scroller(
        row,
        style.line_height_px() + plan.typography.metrics.metadata_spacing,
    )
}

/// The selected tab already names the season. Only the tabs scroll, so the
/// menu for the episodes underneath stays within reach.
fn view_season_selector(
    selector: &super::model::DetailSeasonSelector,
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
) -> Element<'static, UiMessage> {
    let mut row = Row::new()
        .width(Length::Fill)
        .align_y(Alignment::Center)
        .spacing(sizes.spacing.sm);
    if let [only] = selector.entries.as_slice() {
        row = row.push(
            text(only.label.clone())
                .size(sizes.font.body)
                .width(Length::Fill),
        );
    } else {
        let mut choices = Row::new().spacing(sizes.spacing.sm);
        let selected_id = format!("season-{}", selector.selected_season_id);
        for entry in &selector.entries {
            let selected = entry.id == selected_id;
            let label = if selected {
                format!("✓  {}", entry.label)
            } else {
                entry.label.clone()
            };
            let control = button(
                text(label)
                    .shaping(text::Shaping::Advanced)
                    .size(sizes.font.body),
            )
            .style(ControlStyle::desktop(sizes).button(
                ControlRole::Quiet,
                ControlState {
                    selected,
                    ..Default::default()
                },
            ))
            .padding(sizes.spacing.sm);
            let control = if let Some(message) = &entry.on_press {
                keyboard_action_with_id(
                    control.on_press(message.clone()),
                    message.clone(),
                    plan.scale,
                    format!("detail-{}", entry.id),
                )
            } else {
                control.into()
            };
            choices = choices.push(control);
        }
        let track = scrollable::Scrollbar::default()
            .width(sizes.scale(4.0))
            .scroller_width(sizes.scale(4.0))
            .spacing(sizes.scale(2.0));
        row = row.push(
            scrollable(choices)
                .width(Length::Fill)
                .direction(scrollable::Direction::Horizontal(track)),
        );
    }
    if let Some(menu) = &selector.menu {
        let trigger = if plan.composition == DetailComposition::TenFoot {
            view_action_button(menu, plan, sizes)
        } else {
            detail_popup(menu, sizes, Some(&menu.label), |open, id| {
                ferrex_player_kit::action(
                    &sizes.kit(),
                    format!("{} options", menu.label),
                )
                .only_icon(Icon::Ellipsis)
                .quiet()
                .on(menu.menu_open)
                .id(id)
                .on_press(open)
                .into()
            })
        };
        row = row.push(trigger);
    }
    row.into()
}

pub fn view_action_cluster(
    actions: &[DetailAction],
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
) -> Element<'static, UiMessage> {
    let mut row = Row::new()
        .spacing(plan.action_cluster.gap)
        .align_y(Alignment::Center);
    for action in actions {
        row = row.push(view_action_button(action, plan, sizes));
    }
    row.wrap().into()
}

pub fn view_sections(
    sections: &[DetailSection],
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
) -> Element<'static, UiMessage> {
    if sections.is_empty() {
        return Space::new().into();
    }

    let columns = plan.section_grid.columns.max(1);
    let mut outer = Column::new().spacing(plan.section_grid.gap);
    let mut current: Vec<&DetailSection> = Vec::with_capacity(columns);

    for section in sections.iter() {
        if matches!(section, DetailSection::Cast(_)) {
            if !current.is_empty() {
                outer = outer.push(view_section_row(&current, plan, sizes));
                current.clear();
            }
            outer = outer.push(view_section(section, plan, sizes));
            continue;
        }

        current.push(section);
        if current.len() == columns {
            outer = outer.push(view_section_row(&current, plan, sizes));
            current.clear();
        }
    }

    if !current.is_empty() {
        outer = outer.push(view_section_row(&current, plan, sizes));
    }

    outer.into()
}

fn view_section_row(
    sections: &[&DetailSection],
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
) -> Element<'static, UiMessage> {
    let matched_panel_height =
        matched_overview_fact_panel_height(sections, plan, sizes);
    let mut row = Row::new()
        .spacing(plan.section_grid.gap)
        .align_y(Alignment::Start)
        .width(Length::Fill);

    for section in sections {
        row = row.push(view_section_with_panel_height(
            section,
            plan,
            sizes,
            matched_panel_height,
        ));
    }

    row.into()
}

fn matched_overview_fact_panel_height(
    sections: &[&DetailSection],
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
) -> Option<f32> {
    if sections.len() < 2 {
        return None;
    }

    let row_columns = sections.len().max(1);
    let overview_height = sections.iter().find_map(|section| match section {
        DetailSection::Overview(section) => {
            Some(overview_panel_height(section, plan, sizes, row_columns))
        }
        _ => None,
    });
    let fact_height = sections.iter().find_map(|section| match section {
        DetailSection::Facts(section) => {
            Some(fact_panel_height(section, plan, sizes))
        }
        _ => None,
    });

    overview_height.zip(fact_height).map(|(overview, facts)| {
        overview.max(facts).max(plan.section_grid.panel_min_height)
    })
}

fn overview_panel_height(
    section: &DetailOverviewSection,
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
    row_columns: usize,
) -> f32 {
    let body_style = plan.typography.overview_body;
    panel_chrome_height(plan, sizes)
        + estimated_text_height(
            &section.body,
            body_style,
            section_panel_body_width(plan, sizes, row_columns),
        )
}

fn fact_panel_height(
    section: &DetailFactPanel,
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
) -> f32 {
    let row_count = match plan.typography.metrics.fact_layout_mode {
        DetailFactLayoutMode::TwoColumn if section.facts.len() > 1 => {
            section.facts.len().div_ceil(2)
        }
        _ => section.facts.len(),
    };
    let row_spacing = sizes.spacing.sm * row_count.saturating_sub(1) as f32;

    panel_chrome_height(plan, sizes)
        + row_count as f32 * fact_row_height(plan, sizes)
        + row_spacing
}

fn fact_row_height(plan: &DetailLayoutPlan, sizes: &SizeProvider) -> f32 {
    let label_height = text_budget_height(plan.typography.fact_label);
    let value_height = text_budget_height(plan.typography.fact_value);

    match plan.typography.metrics.fact_layout_mode {
        DetailFactLayoutMode::Stacked => {
            label_height + sizes.spacing.xs + value_height
        }
        DetailFactLayoutMode::Inline | DetailFactLayoutMode::TwoColumn => {
            label_height.max(value_height)
        }
    }
}

fn panel_chrome_height(plan: &DetailLayoutPlan, sizes: &SizeProvider) -> f32 {
    sizes.spacing.md * 2.0
        + text_budget_height(plan.typography.section_title)
        + sizes.spacing.sm
}

fn section_panel_body_width(
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
    row_columns: usize,
) -> f32 {
    let columns = row_columns.max(1);
    let total_gap = plan.section_grid.gap * columns.saturating_sub(1) as f32;
    let panel_width =
        ((plan.content_width - total_gap) / columns as f32).max(1.0);

    (panel_width - sizes.spacing.md * 2.0).max(1.0)
}

fn estimated_text_height(
    content: &str,
    style: DetailTextStyle,
    width: f32,
) -> f32 {
    let budgeted_lines = style.max_lines().unwrap_or(1) as usize;
    let estimated_lines = estimate_wrapped_lines(content, style, width);

    style.line_height_px() * budgeted_lines.max(estimated_lines) as f32
}

fn estimate_wrapped_lines(
    content: &str,
    style: DetailTextStyle,
    width: f32,
) -> usize {
    let content = content.trim();
    if content.is_empty() {
        return 1;
    }

    if matches!(
        style.overflow,
        DetailTextOverflow::SingleLineEllipsis
            | DetailTextOverflow::HorizontalScroll
    ) {
        return 1;
    }

    let average_glyph_width = (style.size * 0.62).max(1.0);
    let chars_per_line =
        (width / average_glyph_width).floor().max(1.0) as usize;

    content
        .lines()
        .map(|line| estimate_paragraph_lines(line, chars_per_line))
        .sum::<usize>()
        .max(1)
}

fn estimate_paragraph_lines(line: &str, chars_per_line: usize) -> usize {
    let mut lines = 1usize;
    let mut current_len = 0usize;

    for word in line.split_whitespace() {
        let word_len = word.chars().count();
        let separator = usize::from(current_len > 0);

        if current_len > 0
            && current_len + separator + word_len > chars_per_line
        {
            lines += 1;
            current_len = word_len;
        } else {
            current_len += separator + word_len;
        }

        while current_len > chars_per_line {
            lines += 1;
            current_len -= chars_per_line;
        }
    }

    lines
}

pub fn view_section(
    section: &DetailSection,
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
) -> Element<'static, UiMessage> {
    view_section_with_panel_height(section, plan, sizes, None)
}

fn view_section_with_panel_height(
    section: &DetailSection,
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
    matched_panel_height: Option<f32>,
) -> Element<'static, UiMessage> {
    match section {
        DetailSection::Overview(section) => view_overview_section_with_height(
            section,
            plan,
            sizes,
            matched_panel_height,
        ),
        DetailSection::Facts(section) => view_fact_panel_with_height(
            section,
            plan,
            sizes,
            matched_panel_height,
        ),
        DetailSection::Cast(section) => view_cast_section(section, plan, sizes),
        DetailSection::Technical(section) => {
            view_technical_section(section, plan, sizes)
        }
        DetailSection::RelationshipRail(section) => {
            view_relationship_rail(section, plan, sizes)
        }
        DetailSection::Empty(section) => view_empty_state(section, sizes),
    }
}

pub fn view_overview_section(
    section: &DetailOverviewSection,
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
) -> Element<'static, UiMessage> {
    view_overview_section_with_height(section, plan, sizes, None)
}

fn view_overview_section_with_height(
    section: &DetailOverviewSection,
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
    matched_panel_height: Option<f32>,
) -> Element<'static, UiMessage> {
    let body_style = plan.typography.overview_body;
    view_panel_compat_with_height(
        &section.title,
        styled_text(
            section.body.clone(),
            body_style,
            detail_text_color(body_style.color_intent),
            Length::Fill,
            false,
        ),
        plan,
        sizes,
        matched_panel_height,
    )
}

pub fn view_fact_panel(
    section: &DetailFactPanel,
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
) -> Element<'static, UiMessage> {
    view_fact_panel_with_height(section, plan, sizes, None)
}

fn view_fact_panel_with_height(
    section: &DetailFactPanel,
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
    matched_panel_height: Option<f32>,
) -> Element<'static, UiMessage> {
    let facts: Element<'static, UiMessage> =
        match plan.typography.metrics.fact_layout_mode {
            DetailFactLayoutMode::TwoColumn if section.facts.len() > 1 => {
                let mut rows = Column::new().spacing(sizes.spacing.sm);
                for pair in section.facts.chunks(2) {
                    let mut row = Row::new()
                        .spacing(plan.section_grid.gap.min(sizes.spacing.lg))
                        .align_y(Alignment::Start);
                    for fact in pair {
                        row = row.push(
                            container(view_fact(fact, plan, sizes))
                                .width(Length::FillPortion(1)),
                        );
                    }
                    if pair.len() == 1 {
                        row = row
                            .push(Space::new().width(Length::FillPortion(1)));
                    }
                    rows = rows.push(row);
                }
                rows.into()
            }
            _ => {
                let mut column = Column::new().spacing(sizes.spacing.sm);
                for fact in &section.facts {
                    column = column.push(view_fact(fact, plan, sizes));
                }
                column.into()
            }
        };

    view_panel_compat_with_height(
        &section.title,
        facts,
        plan,
        sizes,
        matched_panel_height,
    )
}

pub fn view_cast_section(
    section: &DetailCastSection,
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
) -> Element<'static, UiMessage> {
    let rail = section.to_media_rail();
    view_media_rail_panel(&rail, plan, sizes)
}

pub fn view_technical_section(
    section: &DetailTechnicalSection,
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
) -> Element<'static, UiMessage> {
    if section.items.is_empty() {
        return view_panel_compat(
            &section.title,
            {
                let caption_style = plan.typography.caption;
                text(section.empty_message.clone().unwrap_or_else(|| {
                    "No technical metadata is available.".to_string()
                }))
                .size(caption_style.size)
                .line_height(caption_style.line_height)
                .color(detail_text_color(caption_style.color_intent))
                .into()
            },
            plan,
            sizes,
        );
    }

    let mut row = Row::new().spacing(sizes.spacing.sm);
    for item in &section.items {
        row = row.push(view_technical_item(item, sizes));
    }

    view_panel_compat(
        &section.title,
        horizontal_scroller(
            row,
            plan.action_cluster.button_height + sizes.spacing.md,
        ),
        plan,
        sizes,
    )
}

pub fn view_relationship_rail(
    section: &DetailRelationshipRail,
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
) -> Element<'static, UiMessage> {
    let rail = section.to_media_rail();
    view_media_rail_panel(&rail, plan, sizes)
}

pub fn view_registered_relationship_rail(
    section: &DetailRelationshipRail,
    key: CarouselKey,
    carousel_state: &VirtualCarouselState,
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
) -> Element<'static, UiMessage> {
    let rail = section.to_media_rail();
    if rail.is_empty() {
        return view_media_rail_panel(&rail, plan, sizes);
    }

    let metrics = plan.rail.metrics_for(rail.card_variant);
    let row = registered_media_rail_row(&rail, carousel_state, plan, sizes);

    view_panel_compat(
        &rail.title,
        registered_horizontal_scroller(
            row,
            metrics.scroll_height,
            key,
            carousel_state,
            metrics,
        ),
        plan,
        sizes,
    )
}

fn view_media_rail_panel(
    rail: &DetailMediaRail,
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
) -> Element<'static, UiMessage> {
    if rail.is_empty() {
        return view_panel_compat(
            &rail.title,
            {
                let caption_style = plan.typography.caption;
                text(rail.empty_message.clone().unwrap_or_else(|| {
                    media_rail_default_empty_message(rail.kind).to_string()
                }))
                .size(caption_style.size)
                .line_height(caption_style.line_height)
                .color(detail_text_color(caption_style.color_intent))
                .into()
            },
            plan,
            sizes,
        );
    }

    let metrics = deck_metrics(rail, plan);
    let mut row = Row::new().spacing(metrics.gap).align_y(Alignment::Start);
    for item in &rail.items {
        row = row.push(view_media_rail_item(
            rail,
            item,
            metrics,
            plan,
            sizes,
            Priority::Preload,
        ));
    }

    view_panel_compat(
        &rail.title,
        media_rail_horizontal_scroller(
            row,
            metrics.scroll_height,
            metrics,
            rail,
        ),
        plan,
        sizes,
    )
}

pub fn view_empty_state(
    empty: &DetailEmptyState,
    sizes: &SizeProvider,
) -> Element<'static, UiMessage> {
    let mut content = Column::new()
        .spacing(sizes.spacing.sm)
        .align_x(Alignment::Center);

    if let Some(icon) = empty.icon {
        content = content
            .push(icon_text_with_size(icon, sizes.icon.xl).color(word::soft()));
    }

    content = content
        .push(
            text(empty.title.clone())
                .size(sizes.font.title)
                .color(word::text()),
        )
        .push(
            text(empty.message.clone())
                .size(sizes.font.body)
                .color(word::soft()),
        );

    container(content)
        .width(Length::Fill)
        .padding(sizes.spacing.xl)
        .align_x(iced::alignment::Horizontal::Center)
        .style(detail_panel_style(DetailTone::Muted))
        .into()
}

pub fn view_backdrop_controls(
    controls: &[DetailBackdropControl],
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
) -> Element<'static, UiMessage> {
    let mut row = Row::new()
        .spacing(sizes.spacing.xs)
        .align_y(Alignment::Center);

    for (index, control) in controls.iter().enumerate() {
        let height = Length::Fixed(plan.backdrop.control_height);
        if plan.composition == DetailComposition::TenFoot {
            row = row.push(
                button(text(control.label.clone()).size(sizes.font.small))
                    .on_press(control.on_press.clone())
                    .padding([sizes.spacing.xs, sizes.spacing.sm])
                    .height(height)
                    .style(theme::Button::Icon.style()),
            );
            continue;
        }
        let mode = control
            .label
            .strip_prefix("Backdrop: ")
            .unwrap_or(&control.label);
        let label = container(
            text(format!("Backdrop · {mode}")).size(sizes.font.small),
        )
        .center_y(Length::Fill);
        let action = button(label)
            .on_press(control.on_press.clone())
            .padding([0., sizes.spacing.md])
            .height(height)
            .style(
                ControlStyle::desktop(sizes)
                    .button(ControlRole::Quiet, ControlState::default()),
            );
        row = row.push(keyboard_action_with_id(
            action,
            control.on_press.clone(),
            plan.scale,
            format!("detail-backdrop-{index}"),
        ));
    }

    container(row)
        .width(Length::Fill)
        .align_x(iced::alignment::Horizontal::Right)
        .into()
}

fn view_title_block(
    model: &DetailPageModel,
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
) -> Element<'static, UiMessage> {
    let mut block = Column::new()
        .spacing(0)
        .width(Length::Fixed(plan.typography.metrics.hero_copy_width));

    if let Some(eyebrow) = &model.eyebrow {
        let style = plan.typography.hero_eyebrow;
        block = push_title_block_role(
            block,
            styled_text(
                eyebrow.clone(),
                style,
                detail_text_color(style.color_intent),
                Length::Fill,
                true,
            ),
            style.spacing_after,
        );
    }

    let mut title_style = plan.typography.hero_title;
    title_style.overflow = DetailTextOverflow::Wrap;
    block = push_title_block_role(
        block,
        styled_text(
            model.title.clone(),
            title_style,
            detail_text_color(title_style.color_intent),
            Length::Fill,
            true,
        ),
        title_style.spacing_after,
    );

    if let Some(subtitle) = &model.subtitle {
        let style = plan.typography.hero_subtitle;
        block = push_title_block_role(
            block,
            styled_text(
                subtitle.clone(),
                style,
                detail_text_color(style.color_intent),
                Length::Fill,
                true,
            ),
            style.spacing_after,
        );
    }

    if !model.metadata.is_empty() {
        let style = plan.typography.metadata;
        block = push_title_block_role(
            block,
            view_metadata_group_for_plan(&model.metadata, plan, sizes),
            style.spacing_after,
        );
    }

    if let Some(overview) = hero_overview(model) {
        let style = plan.typography.hero_overview;
        block = push_title_block_role(
            block,
            styled_text(
                overview.to_string(),
                style,
                detail_text_color(style.color_intent),
                Length::Fill,
                true,
            ),
            style.spacing_after,
        );
    }

    if !model.actions.is_empty() {
        block = block.push(view_page_actions(
            model,
            plan,
            sizes,
            plan.typography.metrics.hero_copy_width,
            false,
        ));
    }

    container(block)
        .width(Length::Fill)
        .align_x(horizontal_alignment(plan.typography.metrics.hero_alignment))
        .into()
}

fn push_title_block_role(
    block: Column<'static, UiMessage>,
    role: Element<'static, UiMessage>,
    spacing_after: f32,
) -> Column<'static, UiMessage> {
    block
        .push(role)
        .push(Space::new().height(Length::Fixed(spacing_after)))
}

fn hero_overview(model: &DetailPageModel) -> Option<&str> {
    model.sections.iter().find_map(|section| match section {
        DetailSection::Overview(overview) => Some(overview.body.as_str()),
        _ => None,
    })
}

fn view_action_button(
    action: &DetailAction,
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
) -> Element<'static, UiMessage> {
    let mut action_plan = *plan;
    action_plan.action_cluster.button_width = action_width(action, plan);
    let plan = &action_plan;
    let surface_mode = detail_action_surface_mode(action);
    if matches!(surface_mode, DetailActionSurfaceMode::Menu) {
        return view_action_menu(action, plan, sizes);
    }

    let disabled = matches!(surface_mode, DetailActionSurfaceMode::Disabled);
    let mut label_style = role_style_for_measure(
        plan,
        DetailTextRole::ActionLabel,
        action_label_text_width(action, plan, sizes),
    );
    // Action labels must remain complete. A fixed single-line clip can hide
    // both ends of a centered label such as "Save to collection".
    label_style.overflow = DetailTextOverflow::Wrap;
    let mut label_row = Row::new()
        .spacing(sizes.spacing.xs)
        .align_y(Alignment::Center);
    if let Some(icon) = action.icon {
        label_row = label_row.push(icon_text_with_size(icon, sizes.icon.sm));
    }
    label_row = label_row.push(action_word(action, label_style));

    let mut content = Column::new()
        .spacing(action_text_spacing(plan, sizes))
        .align_x(Alignment::Center)
        .width(Length::Fill)
        .push(label_row);
    if let Some(subtitle) = &action.subtitle {
        let mut subtitle_style = role_style_for_measure(
            plan,
            DetailTextRole::ActionSubtitle,
            action_button_inner_width(plan, sizes),
        );
        // This is the exact episode/position being requested. Clipping it to
        // one centered line can hide both the episode code and the title.
        subtitle_style.overflow = DetailTextOverflow::Wrap;
        content = content.push(styled_text(
            subtitle.clone(),
            subtitle_style,
            None,
            Length::Fixed(subtitle_style.measure),
            true,
        ));
    }

    // Retain the planned target height for short labels, but let wrapped text
    // grow the target when scaling or a narrow viewport needs extra lines.
    let minimum_content_height =
        (plan.action_cluster.button_height - sizes.spacing.xs * 2.0).max(0.0);
    // Row::push drops zero-width children in the pinned Iced version. Consume
    // a small part of the existing left padding instead of adding a label gap.
    let strut_width = sizes.scale(1.0).min(sizes.spacing.md);
    let mut button = button(
        row![
            Space::new()
                .width(Length::Fixed(strut_width))
                .height(Length::Fixed(minimum_content_height)),
            content,
        ]
        .align_y(Alignment::Center),
    )
    .padding(iced::Padding {
        top: sizes.spacing.xs,
        right: sizes.spacing.md,
        bottom: sizes.spacing.xs,
        left: sizes.spacing.md - strut_width,
    })
    .width(Length::Fixed(plan.action_cluster.button_width))
    .height(Length::Shrink)
    .style(detail_action_style(action.role, disabled, plan, sizes));

    if let Some(message) = &action.on_press {
        button = button.on_press(message.clone());
        if plan.composition != DetailComposition::TenFoot {
            let id = format!("detail-action-{}", action.id);
            let target = media_action(button, message.clone(), plan.scale, id);
            if action.id == super::page::CATCH_UP_ID {
                return hint_tooltip(
                    target,
                    iced::widget::text(
                        "Play a short recap, then stay paused at your place.",
                    )
                    .size(sizes.font.body),
                    iced::widget::tooltip::Position::Bottom,
                    plan.scale,
                )
                .into();
            }
            return target;
        }
    }
    if disabled && let Some(reason) = &action.subtitle {
        return hint_tooltip(
            button,
            iced::widget::text(reason.clone()).size(sizes.font.body),
            iced::widget::tooltip::Position::Bottom,
            plan.scale,
        )
        .into();
    }
    button.into()
}

/// The main More button and the selected season's ellipsis share one popup
/// at a time, including keyboard handling and disabled explanations.
fn detail_popup(
    action: &DetailAction,
    sizes: &SizeProvider,
    heading: Option<&str>,
    trigger: impl FnOnce(UiMessage, String) -> Element<'static, UiMessage>,
) -> Element<'static, UiMessage> {
    use crate::domains::ui::interaction_ui::InteractionMessage;
    use ferrex_player_kit::{bar, item, menu, popup};
    let kit = &sizes.kit();
    let more = format!("detail-menu-{}", action.id);
    let open = InteractionMessage::DetailMenu(Some(action.id.clone())).into();
    let list = action.menu_open.then(|| {
        let lines =
            action.menu_items.iter().enumerate().map(|(index, line)| {
                let command = line.on_press.clone().map(|command| {
                    InteractionMessage::DetailMenuSelected(Box::new(command))
                        .into()
                });
                let entry = item(kit, line.label.clone())
                    .id(format!("{more}-{index}"))
                    .on_press_maybe(command);
                match &line.reason {
                    Some(reason) => entry.remark(reason.clone()),
                    None => entry,
                }
            });
        let list = menu(kit, lines).id("detail-menu-scroll");
        match heading {
            Some(name) => list.header(bar(kit, name.to_owned())).into(),
            None => list.into(),
        }
    });
    let close = InteractionMessage::DetailMenu(None).into();
    popup(kit, trigger(open, more), list, close).into()
}

fn view_action_menu(
    action: &DetailAction,
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
) -> Element<'static, UiMessage> {
    let label_style = role_style_for_measure(
        plan,
        DetailTextRole::ActionLabel,
        action_label_text_width(action, plan, sizes),
    );
    let mut label_row = Row::new()
        .spacing(sizes.spacing.xs)
        .align_y(Alignment::Center);
    if let Some(icon) = action.icon {
        label_row = label_row.push(icon_text_with_size(icon, sizes.icon.sm));
    }
    label_row = label_row.push(action_word(action, label_style));

    let width = plan.action_cluster.button_width;
    let height = plan.action_cluster.button_height;
    let paint = detail_action_style(action.role, false, plan, sizes);
    if plan.composition != DetailComposition::TenFoot {
        return detail_popup(action, sizes, None, |open, id| {
            keyboard_action_with_id(
                button(container(label_row).center_x(width).center_y(height))
                    .padding(0)
                    .style(paint)
                    .on_press(open.clone()),
                open,
                plan.scale,
                id,
            )
        });
    }

    // Keep the established controller popup and inert label for TV.
    // The menu bar clips its own text in a live, scrolled desktop window.
    // Keep the native hit target, popup and dismissal together. Paint the
    // inert label above that target in the same layer as Play and Save.
    let trigger = button(Space::new())
        .padding(0)
        .width(width)
        .height(height)
        .style(paint.clone());
    let label = container(label_row).center_x(width).center_y(height).style(
        move |theme| iced::widget::container::Style {
            text_color: Some(paint(theme, button::Status::Active).text_color),
            ..Default::default()
        },
    );

    let menu_item_style = role_style_for_measure(
        plan,
        DetailTextRole::ActionSubtitle,
        plan.action_cluster.button_width,
    );
    let mut items: Vec<Item<'static, UiMessage, Theme, iced::Renderer>> =
        Vec::new();
    for item in &action.menu_items {
        let item_button = button(styled_text(
            menu_item_label(item),
            menu_item_style,
            detail_text_color(menu_item_style.color_intent),
            Length::Shrink,
            false,
        ))
        .on_press_maybe(item.on_press.clone())
        .style(theme::Button::Secondary.style());
        items.push(Item::new(item_button));
    }

    let menu = Menu::new(items)
        .max_width(plan.action_cluster.button_width.max(220.0 * plan.scale))
        .spacing(0.0)
        .offset(0.0);

    let bar = MenuBar::new(vec![Item::with_menu(trigger, menu)])
        .spacing(0.0)
        .height(Length::Shrink)
        .close_on_item_click(true);

    Stack::new().push(bar).push(label).into()
}

fn action_word(
    action: &DetailAction,
    style: DetailTextStyle,
) -> Element<'static, UiMessage> {
    text(action.label.clone())
        .size(style.size)
        .line_height(style.line_height)
        .font(control_role(action.role).font())
        .wrapping(text_wrapping(style.overflow, false))
        .align_x(text_alignment(style.alignment))
        .into()
}

fn control_role(role: DetailActionRole) -> ControlRole {
    if role == DetailActionRole::Primary {
        ControlRole::Primary
    } else {
        ControlRole::Secondary
    }
}

fn action_button_inner_width(
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
) -> f32 {
    (plan.action_cluster.button_width - sizes.spacing.md * 2.0).max(1.0)
}

fn action_label_text_width(
    action: &DetailAction,
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
) -> f32 {
    let icon_width = action
        .icon
        .map(|_| sizes.icon.sm + sizes.spacing.xs)
        .unwrap_or(0.0);

    (action_button_inner_width(plan, sizes) - icon_width).max(1.0)
}

fn action_text_spacing(plan: &DetailLayoutPlan, sizes: &SizeProvider) -> f32 {
    plan.typography
        .action_subtitle
        .spacing_after
        .min(plan.typography.action_label.spacing_after)
        .clamp(2.0, sizes.spacing.sm.max(2.0))
}

fn view_fact(
    fact: &DetailFact,
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
) -> Element<'static, UiMessage> {
    let label_style = plan.typography.fact_label;
    let value_style = plan.typography.fact_value;
    let label = styled_text(
        fact.label.clone(),
        label_style,
        detail_text_color(label_style.color_intent),
        Length::Fixed(plan.typography.metrics.fact_label_width),
        true,
    );
    let value = styled_text(
        fact.value.clone(),
        value_style,
        tone_text_color(fact.tone),
        Length::Fill,
        true,
    );

    match plan.typography.metrics.fact_layout_mode {
        DetailFactLayoutMode::Stacked => column![
            styled_text(
                fact.label.clone(),
                label_style,
                detail_text_color(label_style.color_intent),
                Length::Fill,
                true,
            ),
            value,
        ]
        .spacing(sizes.spacing.xs)
        .into(),
        DetailFactLayoutMode::Inline | DetailFactLayoutMode::TwoColumn => {
            row![label, value]
                .spacing(sizes.spacing.sm)
                .align_y(Alignment::Start)
                .into()
        }
    }
}

fn view_technical_item(
    item: &DetailTechnicalItem,
    sizes: &SizeProvider,
) -> Element<'static, UiMessage> {
    let mut row = Row::new()
        .spacing(sizes.spacing.xs)
        .align_y(Alignment::Center);
    if let Some(icon) = item.icon {
        row = row.push(icon_text_with_size(icon, sizes.icon.sm));
    }
    row = row
        .push(
            text(item.label.clone())
                .size(sizes.font.small)
                .color(word::soft()),
        )
        .push(
            text(item.value.clone())
                .size(sizes.font.small)
                .color(tone_text_color(item.tone)),
        );

    container(row)
        .padding([sizes.spacing.xs, sizes.spacing.sm])
        .style(pill_style(item.tone))
        .into()
}

fn rail_item_uses_shader_text(
    _variant: DetailRailCardVariant,
    artwork: &DetailArtwork,
) -> bool {
    !matches!(artwork, DetailArtwork::None { .. })
}

/// A row of initials can be shorter than a row of photographs. Preserve
/// the horizontal stride used by the registered cast carousel, and leave
/// real and mixed portraits at their original aspect ratio.
fn deck_metrics(
    rail: &DetailMediaRail,
    plan: &DetailLayoutPlan,
) -> DetailRailMetrics {
    let mut m = plan.rail.metrics_for(rail.card_variant);
    if plan.composition != DetailComposition::TenFoot
        && rail.card_variant == DetailRailCardVariant::Profile
        && !rail.items.is_empty()
        && rail.items.iter().all(|item| {
            matches!(
                item.artwork,
                DetailArtwork::Profile { image_id: None, .. }
            )
        })
    {
        let diameter = m.art_width.min(92. * plan.scale);
        let saved = m.art_height - diameter;
        m.art_width = diameter;
        m.art_height = diameter;
        m.card_height -= saved;
        m.scroll_height -= saved;
    }
    m
}

fn rail_art_layout(
    variant: DetailRailCardVariant,
    metrics: DetailRailMetrics,
) -> DetailArtLayout {
    let aspect = match variant {
        DetailRailCardVariant::StillWide => DetailArtAspect::Still,
        DetailRailCardVariant::Profile | DetailRailCardVariant::Poster => {
            DetailArtAspect::Poster
        }
    };
    DetailArtLayout {
        width: metrics.art_width,
        height: metrics.art_height,
        aspect,
    }
}

/// How round the picture of a card is.
fn rail_art_corner(metrics: DetailRailMetrics) -> f32 {
    if metrics.variant == DetailRailCardVariant::Profile
        && metrics.art_width == metrics.art_height
    {
        return metrics.art_width * 0.5;
    }
    picture::corner(Size::new(metrics.art_width, metrics.art_height))
}

fn artwork_edge(
    metrics: DetailRailMetrics,
    width: f32,
    color: Color,
) -> Element<'static, UiMessage> {
    let corner = rail_art_corner(metrics);
    container(Space::new())
        .width(metrics.art_width)
        .height(metrics.art_height)
        .style(move |_| container::Style {
            border: Border {
                color,
                width,
                radius: corner.into(),
            },
            ..Default::default()
        })
        .into()
}

fn media_rail_item_meta(item: &DetailMediaRailItem) -> Option<String> {
    let mut parts = Vec::new();
    if let Some(meta) = item
        .meta
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        parts.push(meta.to_string());
    }
    if let Some(badge) = item
        .badge
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        parts.push(badge.to_string());
    }
    if let Some(progress) = item.progress {
        let pct = (progress.clamp(0.0, 1.0) * 100.0).round() as u32;
        parts.push(format!("{pct}% watched"));
    }

    (!parts.is_empty()).then(|| parts.join(" • "))
}

pub fn view_detail_media_rail_card(
    rail: &DetailMediaRail,
    item: &DetailMediaRailItem,
    metrics: DetailRailMetrics,
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
    priority: Priority,
) -> Element<'static, UiMessage> {
    media_rail_card_content(rail, item, metrics, plan, sizes, priority, None)
}

/// The same artwork/identity factory with a natural native caption for a
/// caller that owns measured focus and viewport reveal.
pub fn view_detail_media_rail_card_with_native_caption(
    rail: &DetailMediaRail,
    item: &DetailMediaRailItem,
    metrics: DetailRailMetrics,
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
    priority: Priority,
    caption_id: iced::widget::Id,
) -> Element<'static, UiMessage> {
    media_rail_card_content(
        rail,
        item,
        metrics,
        plan,
        sizes,
        priority,
        Some(caption_id),
    )
}

fn media_rail_card_content(
    rail: &DetailMediaRail,
    item: &DetailMediaRailItem,
    metrics: DetailRailMetrics,
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
    priority: Priority,
    native_caption: Option<iced::widget::Id>,
) -> Element<'static, UiMessage> {
    let image_layout = rail_art_layout(rail.card_variant, metrics);
    let desktop = plan.composition != DetailComposition::TenFoot;
    let uses_shader_text = !desktop
        && native_caption.is_none()
        && rail_item_uses_shader_text(rail.card_variant, &item.artwork);
    let item_identity = format!("{}:{}", rail.stable_key, item.stable_id);
    let image_request_size = item.request_size();
    let meta = media_rail_item_meta(item);
    let image = view_artwork(
        &item.artwork,
        image_layout,
        priority,
        Length::Fixed(image_layout.width),
        Length::Fixed(image_layout.height),
        DetailArtworkRenderOptions {
            desktop,
            item_identity: Some(item_identity.as_str()),
            carousel_key: rail.carousel_key.as_ref(),
            request_size: image_request_size,
            skip_request: image_request_size.is_none(),
            profile_name: (rail.card_variant == DetailRailCardVariant::Profile)
                .then_some(item.title.as_str()),
            shader_title: uses_shader_text.then_some(item.title.as_str()),
            shader_meta: uses_shader_text.then_some(meta.as_deref()).flatten(),
            shader_text_zone_height: uses_shader_text
                .then_some(metrics.text_zone_height),
        },
    );

    let image: Element<'static, UiMessage> = if !desktop
        && let Some((label, play)) = &item.on_play
    {
        iced::widget::stack![
            image,
            container(
                button(text(label.clone()).size(sizes.font.small))
                    .padding(sizes.spacing.sm)
                    .on_press(play.clone())
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .align_right(Length::Fill)
            .align_bottom(Length::Fill)
        ]
        .into()
    } else if desktop && rail.card_variant == DetailRailCardVariant::Profile {
        // Keep the original image widget and its in-flight texture when
        // the selection changes. Only the overlay needs to respond.
        iced::widget::stack![
            image,
            glass::rim(
                (metrics.art_width, metrics.art_height),
                rail_art_corner(metrics),
                item.selected,
                plan.scale,
                None
            )
        ]
        .into()
    } else if desktop && item.selected {
        iced::widget::stack![
            image,
            artwork_edge(metrics, sizes.scale(2.), theme::design_accent())
        ]
        .into()
    } else {
        image
    };
    let title_style = plan.typography.rail_title;
    let subtitle_style = plan.typography.rail_subtitle;
    let portrait =
        desktop && rail.card_variant == DetailRailCardVariant::Profile;
    let mut content = Column::new()
        .spacing(if uses_shader_text {
            0.0
        } else {
            sizes.spacing.xs
        })
        .width(Length::Fixed(metrics.card_width))
        .height(if native_caption.is_some() || portrait {
            Length::Shrink
        } else {
            Length::Fixed(metrics.card_height)
        })
        .push(image);

    if rail.card_variant == DetailRailCardVariant::Profile {
        content = content.align_x(Alignment::Center);
    }

    if let Some(caption_id) = native_caption {
        let mut title_style = title_style;
        let mut subtitle_style = subtitle_style;
        title_style.overflow = DetailTextOverflow::Wrap;
        subtitle_style.overflow = DetailTextOverflow::Wrap;
        let mut captions = column![styled_text(
            item.title.clone(),
            title_style,
            detail_text_color(title_style.color_intent),
            Length::Fill,
            false,
        )]
        .spacing(sizes.spacing.xs)
        .width(Length::Fill);
        if let Some(meta) = meta {
            captions = captions.push(styled_text(
                meta,
                subtitle_style,
                detail_text_color(subtitle_style.color_intent),
                Length::Fill,
                false,
            ));
        }
        content = content
            .push(container(captions).id(caption_id).width(Length::Fill));
    } else if desktop {
        use crate::domains::ui::views::library_surface::card_text::{
            Treatment, styled,
        };
        let scale = plan.scale;
        let ink = if portrait && item.selected {
            theme::design_accent()
        } else {
            word::text()
        };
        let name = styled(
            None,
            item.title.clone(),
            15. * scale,
            2,
            ink,
            if portrait {
                Treatment::PersonName
            } else {
                Treatment::Label
            },
        );
        // Reserve the second title line on media cards. A portrait uses
        // the extra room for its connector after the actual name and role.
        let title = if portrait {
            name
        } else {
            container(name).height(36. * scale).into()
        };
        let detail = styled(
            None,
            meta.unwrap_or_default(),
            13. * scale,
            1,
            word::soft(),
            if portrait {
                Treatment::PersonRole
            } else {
                Treatment::Label
            },
        );
        content = content.push(
            column![title, detail]
                .spacing(2. * scale)
                .width(Length::Fill),
        );
    } else if !uses_shader_text {
        content = content
            .push(styled_text(
                item.title.clone(),
                title_style,
                detail_text_color(title_style.color_intent),
                Length::Fill,
                true,
            ))
            .push(styled_text(
                meta.unwrap_or_default(),
                subtitle_style,
                detail_text_color(subtitle_style.color_intent),
                Length::Fill,
                true,
            ));
    }

    if let Some(progress) = item.progress {
        content = content.push(
            iced::widget::progress_bar(0.0..=1.0, progress)
                .style(theme::Progress::style())
                .girth(3),
        );
    }
    if portrait {
        // Use the remaining height after the actual caption, including
        // the space reserved for a second name line and the scrollbar.
        // The connector scrolls and clips with its portrait.
        use crate::domains::ui::connections::credits::{
            SELECTED_PERSON, stage,
        };
        let mut tile = column![content]
            .spacing(sizes.spacing.xs)
            .height(metrics.scroll_height);
        if item.selected {
            // A horizontal scrollbar is drawn over the bottom of its row.
            // Keep the dot clear of it, including at larger text sizes.
            let span = metrics.stride * rail.items.len() as f32 - metrics.gap;
            if metrics.scrollbar_policy != DetailRailScrollbarPolicy::Hidden
                && span > plan.content_width
            {
                tile = tile.padding(iced::Padding::new(0.).bottom(14.));
            }
            tile = tile.push(stage::stem(
                plan.scale,
                metrics.card_width,
                Length::Fill,
            ));
        }
        let tile = container(tile);
        if item.selected {
            tile.id(SELECTED_PERSON).into()
        } else {
            tile.into()
        }
    } else if !desktop && item.selected {
        container(content)
            .style(|_| container::Style {
                border: Border {
                    width: 2.0,
                    color: theme::design_accent(),
                    radius: 8.0.into(),
                },
                ..Default::default()
            })
            .into()
    } else {
        content.into()
    }
}

fn view_media_rail_item(
    rail: &DetailMediaRail,
    item: &DetailMediaRailItem,
    metrics: DetailRailMetrics,
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
    priority: Priority,
) -> Element<'static, UiMessage> {
    let content =
        view_detail_media_rail_card(rail, item, metrics, plan, sizes, priority);

    let desktop = plan.composition != DetailComposition::TenFoot;
    let card = if rail.activation_policy.allows_item_activation()
        && let Some(message) = &item.on_press
    {
        let profile =
            desktop && rail.card_variant == DetailRailCardVariant::Profile;
        let click = if profile {
            crate::domains::ui::connections::credits::pointer_action(
                message.clone(),
            )
        } else {
            message.clone()
        };
        let target = button(content).padding(0).on_press(click);
        if !desktop {
            return target.style(detail_rail_card_button_style(false)).into();
        }
        let target: Element<'static, UiMessage> = if profile {
            // The whole caption stays clickable. Only the portrait responds
            // visually, without a grey block over the empty carousel stride.
            let ink = if item.selected {
                Color::TRANSPARENT
            } else {
                word::text().scale_alpha(0.72)
            };
            iced::widget::hover(
                target.style(|_, _| button::Style {
                    background: None,
                    ..Default::default()
                }),
                container(artwork_edge(metrics, sizes.scale(1.5), ink))
                    .center_x(metrics.card_width),
            )
        } else {
            target.style(detail_rail_card_button_style(true)).into()
        };
        media_card(
            target,
            message.clone(),
            plan.scale,
            format!("rail-{}-{}", rail.stable_key, item.stable_id),
            None,
            // The keyboard ring also encloses the name and the role.
            Ring::Around {
                corner: picture::corner(Size::new(
                    metrics.card_width,
                    metrics.card_height,
                )),
            },
        )
    } else {
        content
    };

    // Inspection and playback are sibling focus stops. Nesting the play
    // button in the card would focus both on a single pointer press.
    if desktop && let Some((label, play)) = &item.on_play {
        let sign = on_picture(&sizes.kit(), Icon::Play, label.clone());
        let button = button(sign)
            .padding(0)
            .style(theme::Button::MediaCard.style())
            .on_press(play.clone());
        let action = media_action(
            button,
            play.clone(),
            plan.scale,
            format!("rail-play-{}-{}", rail.stable_key, item.stable_id),
        );
        let action = hint_tooltip(
            action,
            text(label.clone())
                .size(sizes.font.small)
                .shaping(text::Shaping::Advanced),
            iced::widget::tooltip::Position::Top,
            plan.scale,
        );
        return iced::widget::stack![
            card,
            container(action)
                .align_right(Length::Fixed(metrics.art_width))
                .align_bottom(Length::Fixed(metrics.art_height))
        ]
        .into();
    }
    card
}

/// Compatibility glue for legacy detail callers that have not migrated to the
/// Theater Plate foreground stage. New detail stage renderers should use the
/// semantic shelf/band/ribbon functions above instead of this generic panel.
fn view_panel_compat(
    title: &str,
    body: Element<'static, UiMessage>,
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
) -> Element<'static, UiMessage> {
    view_panel_compat_with_height(title, body, plan, sizes, None)
}

fn view_panel_compat_with_height(
    title: &str,
    body: Element<'static, UiMessage>,
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
    matched_panel_height: Option<f32>,
) -> Element<'static, UiMessage> {
    let title_style = plan.typography.section_title;
    let content = Column::new()
        .spacing(sizes.spacing.sm)
        .push(styled_text(
            title.to_string(),
            title_style,
            detail_text_color(title_style.color_intent),
            Length::Fill,
            true,
        ))
        .push(body);

    container(content)
        .width(Length::Fill)
        .height(
            matched_panel_height
                .map(Length::Fixed)
                .unwrap_or(Length::Shrink),
        )
        .padding(sizes.spacing.md)
        .clip(true)
        .style(detail_panel_style(DetailTone::Neutral))
        .into()
}

fn apply_artwork_render_options(
    mut image: ImageFor,
    options: DetailArtworkRenderOptions<'_>,
) -> ImageFor {
    if let Some(identity) = options.item_identity {
        image = image.item_identity(identity);
    }
    if let Some(key) = options.carousel_key {
        image = image.carousel_key(key.clone());
    }
    if let Some(height) = options.shader_text_zone_height {
        image = image.shader_text_zone_height(height);
    }
    if let Some(title) = options.shader_title {
        image = image.title(title);
    }
    if let Some(meta) = options.shader_meta {
        image = image.meta(meta);
    }
    image
}

fn view_artwork(
    artwork: &DetailArtwork,
    layout: DetailArtLayout,
    priority: Priority,
    width: Length,
    height: Length,
    options: DetailArtworkRenderOptions<'_>,
) -> Element<'static, UiMessage> {
    match artwork {
        DetailArtwork::Poster {
            media_uuid,
            image_id,
            placeholder,
            request_size,
            theme_color,
            animation,
            face,
            rotation_y,
            ..
        } => {
            let request_size = options.request_size.unwrap_or(*request_size);
            let mut image = image_for(*media_uuid)
                .iid(*image_id)
                .skip_request(image_id.is_none() || options.skip_request)
                .request_size(request_size)
                .display_size(layout.width, layout.height)
                .priority(priority)
                .placeholder(*placeholder)
                .tight_bounds();

            if let Some(color) = theme_color {
                image = image.theme_color(*color);
            }
            if let Some(animation) = animation {
                image = image.animation_behavior(*animation);
            } else {
                image = image.no_animation();
            }
            if let Some(face) = face {
                image = image.menu_face(*face);
            }
            if let Some(rotation_y) = rotation_y {
                image = image.rotation_y(*rotation_y);
            }

            apply_artwork_render_options(image, options)
                .artwork(options.desktop)
        }
        DetailArtwork::Still {
            media_uuid,
            image_id,
            ..
        } => {
            let request_size =
                options.request_size.unwrap_or_else(ImageSize::thumbnail);
            let image = image_for(*media_uuid)
                .iid(*image_id)
                .skip_request(image_id.is_none() || options.skip_request)
                .request_size(request_size)
                .display_size(layout.width, layout.height)
                .priority(priority)
                .placeholder(Icon::Clapperboard)
                .tight_bounds()
                .no_animation();
            apply_artwork_render_options(image, options)
                .artwork(options.desktop)
        }
        DetailArtwork::Profile {
            media_uuid,
            image_id,
            ..
        } => {
            let request_size =
                options.request_size.unwrap_or_else(ImageSize::profile);
            let image = image_for(*media_uuid)
                .iid(*image_id)
                .skip_request(image_id.is_none() || options.skip_request)
                .request_size(request_size)
                .display_size(layout.width, layout.height)
                .priority(priority)
                .placeholder(Icon::User)
                .tight_bounds()
                .no_animation();
            let image = if let Some(name) = options.profile_name {
                image.initials_for(name)
            } else {
                image
            };
            let image = if image_id.is_none() && layout.width == layout.height {
                image.radius(layout.width * 0.5)
            } else {
                image
            };
            apply_artwork_render_options(image, options)
                .artwork(options.desktop)
        }
        DetailArtwork::Cover {
            handle,
            placeholder,
            ..
        } => {
            // An episode may inherit its parent's portrait. Fill the
            // still frame, just as a native series does, while retaining
            // the entire printed cover on albums and posters.
            let corner =
                picture::corner(Size::new(layout.width, layout.height));
            match handle {
                Some(handle) if layout.width > 1.25 * layout.height => {
                    iced::widget::image(handle.clone())
                        .content_fit(iced::ContentFit::Cover)
                        .width(width)
                        .height(height)
                        .border_radius(corner)
                        .into()
                }
                Some(handle) => container(
                    iced::widget::image(handle.clone())
                        .content_fit(iced::ContentFit::Contain)
                        .expand(true)
                        .border_radius(corner),
                )
                .center_x(width)
                .center_y(height)
                .into(),
                None => container(icon_text_with_size(
                    *placeholder,
                    (layout.width * 0.2).clamp(16., 64.),
                ))
                .center_x(width)
                .center_y(height)
                .style(theme::cover(corner))
                .into(),
            }
        }
        DetailArtwork::None { label } => {
            container(text(label.clone()).size(14).color(word::soft()))
                .width(width)
                .height(height)
                .align_x(iced::alignment::Horizontal::Center)
                .align_y(iced::alignment::Vertical::Center)
                .style(detail_panel_style(DetailTone::Muted))
                .into()
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
struct RegisteredRailWindow {
    visible_range: Range<usize>,
    leading_spacer: f32,
    trailing_spacer: f32,
    item_width: f32,
    item_spacing: f32,
}

fn registered_rail_window(
    item_count: usize,
    carousel_state: &VirtualCarouselState,
    metrics: DetailRailMetrics,
) -> RegisteredRailWindow {
    let item_width = metrics.card_width.max(1.0);
    let item_spacing = metrics.gap.max(0.0);
    let stride = (item_width + item_spacing).max(1.0);
    let fallback_overscan = carousel_state.overscan_after.max(metrics.overscan);
    let fallback_end = item_count.min(
        carousel_state
            .items_per_page
            .saturating_add(fallback_overscan)
            .max(1),
    );
    let visible_range =
        if carousel_state.visible_range.is_empty() && item_count > 0 {
            0..fallback_end
        } else {
            carousel_state.visible_range.start.min(item_count)
                ..carousel_state.visible_range.end.min(item_count)
        };
    let leading_spacer = visible_range.start as f32 * stride;
    let trailing_spacer = if visible_range.end < item_count {
        (item_count - visible_range.end) as f32 * stride
    } else {
        0.0
    };

    RegisteredRailWindow {
        visible_range,
        leading_spacer,
        trailing_spacer,
        item_width,
        item_spacing,
    }
}

fn registered_media_rail_row(
    rail: &DetailMediaRail,
    carousel_state: &VirtualCarouselState,
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
) -> Row<'static, UiMessage> {
    let metrics = deck_metrics(rail, plan);
    let window =
        registered_rail_window(rail.items.len(), carousel_state, metrics);

    let mut item_row = Row::new().spacing(0);

    if window.leading_spacer > 0.0 {
        item_row = item_row
            .push(Space::new().width(Length::Fixed(window.leading_spacer)));
    }

    let mut first_item = true;
    for idx in window.visible_range.clone() {
        if !first_item {
            item_row = item_row
                .push(Space::new().width(Length::Fixed(window.item_spacing)));
        }
        item_row = item_row.push(
            container(view_media_rail_item(
                rail,
                &rail.items[idx],
                metrics,
                plan,
                sizes,
                Priority::Visible,
            ))
            .width(Length::Fixed(window.item_width))
            .align_x(iced::alignment::Horizontal::Center),
        );
        first_item = false;
    }

    if window.trailing_spacer > 0.0 {
        item_row = item_row
            .push(Space::new().width(Length::Fixed(window.trailing_spacer)));
    }

    item_row
}

fn detail_rail_scrollbar(metrics: DetailRailMetrics) -> scrollable::Scrollbar {
    match metrics.scrollbar_policy {
        DetailRailScrollbarPolicy::Hidden => scrollable::Scrollbar::hidden(),
        DetailRailScrollbarPolicy::Overlay => {
            scrollable::Scrollbar::default().scroller_width(4).margin(2)
        }
        DetailRailScrollbarPolicy::Always => scrollable::Scrollbar::default()
            .width(8)
            .scroller_width(4)
            .margin(2)
            .spacing(2),
    }
}

fn registered_horizontal_scroller(
    row: Row<'static, UiMessage>,
    height: f32,
    key: CarouselKey,
    carousel_state: &VirtualCarouselState,
    metrics: DetailRailMetrics,
) -> Element<'static, UiMessage> {
    let key_for_scroll = key.clone();
    let key_for_enter = key.clone();
    let key_for_exit = key;

    let scroll = scrollable(row)
        .id(carousel_state.scrollable_id.clone())
        .direction(scrollable::Direction::Horizontal(detail_rail_scrollbar(
            metrics,
        )))
        .on_scroll(move |viewport| {
            UiMessage::VirtualCarousel(
                VirtualCarouselMessage::ViewportChanged {
                    key: key_for_scroll.clone(),
                    scroll_x: viewport.absolute_offset().x,
                    viewport_width: viewport.bounds().width,
                },
            )
        })
        .width(Length::Fill)
        .height(Length::Fixed(height));
    let scroll: Element<'static, UiMessage> = container(scroll)
        .width(Length::Fill)
        .height(Length::Fixed(height))
        .clip(true)
        .into();
    let scroll = detail_rail_scroller_with_edge_fades(
        scroll,
        height,
        metrics,
        carousel_state.scroll_x > 0.5,
        carousel_state.scroll_x + 0.5 < carousel_state.max_scroll,
    );

    mouse_area(scroll)
        .on_enter(UiMessage::VirtualCarousel(
            VirtualCarouselMessage::FocusKey(key_for_enter),
        ))
        .on_exit(UiMessage::VirtualCarousel(VirtualCarouselMessage::BlurKey(
            key_for_exit,
        )))
        .into()
}

fn media_rail_horizontal_scroller(
    row: Row<'static, UiMessage>,
    height: f32,
    metrics: DetailRailMetrics,
    rail: &DetailMediaRail,
) -> Element<'static, UiMessage> {
    let scroll = scrollable(row)
        .direction(scrollable::Direction::Horizontal(detail_rail_scrollbar(
            metrics,
        )))
        .width(Length::Fill)
        .height(Length::Fixed(height));
    let scroll = if rail.card_variant == DetailRailCardVariant::Profile
        && rail.items.iter().any(|item| item.selected)
    {
        scroll.id(crate::domains::ui::connections::credits::SELECTED_STRIP)
    } else {
        scroll
    };

    container(scroll)
        .width(Length::Fill)
        .height(Length::Fixed(height))
        .clip(true)
        .into()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RailEdgeFadeSide {
    Left,
    Right,
}

/// Lets the cards fade out at each end where the row goes on.
fn detail_rail_scroller_with_edge_fades(
    scroll: Element<'static, UiMessage>,
    height: f32,
    metrics: DetailRailMetrics,
    before: bool,
    after: bool,
) -> Element<'static, UiMessage> {
    let fade_width = metrics
        .edge_fade_width
        .min(metrics.card_width * 0.5)
        .max(0.0);
    if fade_width <= 0.0 {
        return scroll;
    }

    let fades = row![
        rail_edge_fade(RailEdgeFadeSide::Left, before, fade_width, height),
        Space::new()
            .width(Length::Fill)
            .height(Length::Fixed(height)),
        rail_edge_fade(RailEdgeFadeSide::Right, after, fade_width, height),
    ]
    .width(Length::Fill)
    .height(Length::Fixed(height));

    Stack::new()
        .push(scroll)
        .push(fades)
        .width(Length::Fill)
        .height(Length::Fixed(height))
        .into()
}

fn rail_edge_fade(
    side: RailEdgeFadeSide,
    shown: bool,
    width: f32,
    height: f32,
) -> Element<'static, UiMessage> {
    let style = rail_edge_fade_style(side);
    container(Space::new())
        .width(Length::Fixed(width))
        .height(Length::Fixed(height))
        .style(move |theme| {
            if shown {
                style(theme)
            } else {
                container::Style::default()
            }
        })
        .into()
}

fn rail_edge_fade_style(
    side: RailEdgeFadeSide,
) -> impl Fn(&Theme) -> container::Style + Clone {
    move |_| {
        // Zero points up, and the angle grows clockwise.
        let inwards = iced::Radians(match side {
            RailEdgeFadeSide::Left => FRAC_PI_2,
            RailEdgeFadeSide::Right => 3.0 * FRAC_PI_2,
        });

        container::Style {
            background: Some(Background::Gradient(
                iced::gradient::Linear::new(inwards)
                    .add_stop(0.0, tone::raised())
                    .add_stop(1.0, tone::raised().scale_alpha(0.0))
                    .into(),
            )),
            ..Default::default()
        }
    }
}

fn horizontal_scroller(
    row: Row<'static, UiMessage>,
    height: f32,
) -> Element<'static, UiMessage> {
    let scroll = scrollable(row)
        .direction(scrollable::Direction::Horizontal(
            scrollable::Scrollbar::default().scroller_width(4).margin(2),
        ))
        .width(Length::Fill)
        .height(Length::Fixed(height));

    container(scroll)
        .width(Length::Fill)
        .height(Length::Fixed(height))
        .clip(true)
        .into()
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct MetadataRenderGroups {
    inline_labels: Vec<String>,
    chips: Vec<DetailMetadataPill>,
}

/// The fixed icon width and row gap participate in Iced's measured item width.
/// No-icon metadata keeps its original text element and geometry.
fn metadata_icon_label(
    pill: &DetailMetadataPill,
    label: Element<'static, UiMessage>,
    sizes: &SizeProvider,
) -> Element<'static, UiMessage> {
    let Some(icon) = pill.icon else { return label };
    let mut size = sizes.icon.sm;
    let mut sign = icon_text_with_size(icon, size);
    if pill.kind == DetailMetadataKind::Source {
        // As high as the words, so that the line stays where it was.
        size *= 0.8;
        sign = sign.size(size).line_height(1.0);
    }
    row![
        sign.width(Length::Fixed(size))
            .color(tone_text_color(pill.tone)),
        label
    ]
    .spacing(sizes.spacing.xs)
    .align_y(Alignment::Center)
    .into()
}

fn metadata_render_groups(
    metadata: &[DetailMetadataPill],
) -> MetadataRenderGroups {
    let mut inline_labels = Vec::new();
    let mut chips = Vec::new();

    for item in metadata {
        let label = item.label.trim();
        if label.is_empty() {
            continue;
        }

        if item.renders_as_chip() {
            chips.push(item.clone());
        } else {
            inline_labels.push(label.to_string());
        }
    }

    MetadataRenderGroups {
        inline_labels,
        chips,
    }
}

fn styled_text(
    content: String,
    style: DetailTextStyle,
    color: impl Into<Option<Color>>,
    width: Length,
    bounded: bool,
) -> Element<'static, UiMessage> {
    let color = color.into();
    let max_lines = bounded.then(|| style.max_lines()).flatten();
    let wrapping = text_wrapping(style.overflow, max_lines.is_some());
    let mut label = text(content)
        .size(style.size)
        .line_height(style.line_height)
        .width(width)
        .wrapping(wrapping)
        .align_x(text_alignment(style.alignment))
        .style(move |_| text::Style { color });

    if let Some(lines) = max_lines {
        let height = style.line_height_px() * f32::from(lines);
        label = label.height(Length::Fixed(height));
        container(label)
            .width(width)
            .height(Length::Fixed(height))
            .clip(true)
            .into()
    } else {
        label.into()
    }
}

fn text_budget_height(style: DetailTextStyle) -> f32 {
    style.line_height_px() * f32::from(style.max_lines().unwrap_or(1))
}

fn text_wrapping(overflow: DetailTextOverflow, bounded: bool) -> Wrapping {
    match overflow {
        DetailTextOverflow::SingleLineEllipsis
        | DetailTextOverflow::HorizontalScroll => Wrapping::None,
        DetailTextOverflow::Wrap => Wrapping::WordOrGlyph,
        DetailTextOverflow::MultiLine { .. } if bounded => {
            Wrapping::WordOrGlyph
        }
        DetailTextOverflow::MultiLine { .. } => Wrapping::Word,
    }
}

fn text_alignment(
    alignment: DetailTextAlignment,
) -> iced::widget::text::Alignment {
    match alignment {
        DetailTextAlignment::Start => iced::widget::text::Alignment::Left,
        DetailTextAlignment::Center => iced::widget::text::Alignment::Center,
        DetailTextAlignment::End => iced::widget::text::Alignment::Right,
    }
}

fn horizontal_alignment(
    alignment: DetailTextAlignment,
) -> alignment::Horizontal {
    match alignment {
        DetailTextAlignment::Start => alignment::Horizontal::Left,
        DetailTextAlignment::Center => alignment::Horizontal::Center,
        DetailTextAlignment::End => alignment::Horizontal::Right,
    }
}

fn detail_text_color(intent: DetailColorIntent) -> Color {
    match intent {
        DetailColorIntent::Primary => word::text(),
        DetailColorIntent::Secondary => word::soft(),
        DetailColorIntent::Subdued => word::dim_lit(),
        DetailColorIntent::Dimmed => word::dim(),
        DetailColorIntent::Accent => theme::design_accent(),
        DetailColorIntent::Success => word::good(),
        DetailColorIntent::Warning => word::attention(),
        DetailColorIntent::Error => word::danger(),
    }
}

fn tone_text_color(tone: DetailTone) -> Color {
    match tone {
        DetailTone::Neutral => word::text(),
        DetailTone::Accent => theme::design_accent(),
        DetailTone::Success => word::good(),
        DetailTone::Warning => word::attention(),
        DetailTone::Danger => word::danger(),
        DetailTone::Muted => word::soft(),
    }
}

fn detail_panel_style(
    tone: DetailTone,
) -> impl Fn(&Theme) -> container::Style + Clone {
    move |_| {
        let border_color = match tone {
            DetailTone::Accent => theme::design_accent(),
            DetailTone::Success => word::good(),
            DetailTone::Warning => word::attention(),
            DetailTone::Danger => word::danger(),
            DetailTone::Muted | DetailTone::Neutral => {
                Color::from_rgba(1.0, 1.0, 1.0, 0.14)
            }
        };
        container::Style {
            text_color: Some(word::text()),
            background: Some(tone::well().scale_alpha(0.58).into()),
            border: Border {
                color: border_color,
                width: 1.0,
                radius: 0.0.into(),
            },
            shadow: Shadow::default(),
            snap: false,
        }
    }
}

fn detail_rail_card_button_style(
    desktop: bool,
) -> impl Fn(&Theme, button::Status) -> button::Style + Clone {
    move |_, status| {
        let hovered =
            matches!(status, button::Status::Hovered | button::Status::Pressed);
        let opacity = if desktop && status == button::Status::Pressed {
            0.13
        } else {
            0.06
        };
        button::Style {
            text_color: word::text(),
            background: hovered.then_some(Background::Color(Color::from_rgba(
                1.0, 1.0, 1.0, opacity,
            ))),
            border: Border {
                color: if hovered {
                    Color::from_rgba(1.0, 1.0, 1.0, 0.18)
                } else {
                    Color::TRANSPARENT
                },
                width: if hovered { 1.0 } else { 0.0 },
                radius: if desktop { 0.0 } else { 8.0 }.into(),
            },
            shadow: Shadow::default(),
            snap: false,
        }
    }
}

fn pill_style(tone: DetailTone) -> impl Fn(&Theme) -> container::Style + Clone {
    move |_| container::Style {
        text_color: Some(tone_text_color(tone)),
        background: Some(Background::Color(Color::from_rgba(
            1.0, 1.0, 1.0, 0.11,
        ))),
        border: Border {
            color: Color::from_rgba(1.0, 1.0, 1.0, 0.18),
            width: 1.0,
            ..Default::default()
        },
        shadow: Shadow::default(),
        snap: false,
    }
}

fn detail_action_style(
    role: DetailActionRole,
    disabled: bool,
    plan: &DetailLayoutPlan,
    sizes: &SizeProvider,
) -> impl Fn(&Theme, button::Status) -> button::Style + Clone + 'static {
    let controls = if plan.composition == DetailComposition::TenFoot {
        ControlStyle::couch(sizes)
    } else {
        ControlStyle::desktop(sizes)
    };
    let style = controls.button(control_role(role), ControlState::default());
    let scale = plan.scale;
    move |theme, status| {
        let status = if disabled {
            button::Status::Disabled
        } else if status == button::Status::Disabled {
            button::Status::Active
        } else {
            status
        };
        let mut paint = style(theme, status);
        if !disabled
            && matches!(
                role,
                DetailActionRole::Destructive | DetailActionRole::Toggle
            )
        {
            paint.border.color = if role == DetailActionRole::Destructive {
                word::danger()
            } else {
                theme::design_accent()
            };
            paint.border.width = scale;
        }
        paint
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        domains::ui::views::{
            detail::{
                DetailActionMenuItem, DetailCastMember, DetailInterfaceMode,
                DetailLayoutInput, DetailRailActivationPolicy, DetailRailItem,
                solve_detail_layout,
            },
            virtual_carousel::CarouselConfig,
        },
        infra::{
            constants::layout::{calculations::ScaledLayout, grid, poster},
            design_tokens::{ScalingContext, SizeProvider},
        },
    };

    fn test_sizes() -> SizeProvider {
        SizeProvider::new(ScalingContext::default())
    }

    fn layout_plan() -> DetailLayoutPlan {
        let sizes = test_sizes();
        let layout = ScaledLayout::new(sizes.scale, grid::EFFECTIVE_SPACING);
        solve_detail_layout(DetailLayoutInput::from_runtime(
            1_920.0,
            1_080.0,
            50.0,
            DetailInterfaceMode::Desktop,
            &sizes,
            &layout,
        ))
    }

    fn test_rail_metrics() -> DetailRailMetrics {
        DetailRailMetrics {
            variant: DetailRailCardVariant::StillWide,
            art_width: 140.0,
            art_height: 78.0,
            card_width: 140.0,
            card_height: 120.0,
            stride: 152.0,
            gap: 12.0,
            text_zone_height: 42.0,
            scroll_height: 128.0,
            edge_fade_width: 24.0,
            scrollbar_policy: DetailRailScrollbarPolicy::Overlay,
            overscan: 2,
            visible_rows: 1,
        }
    }

    fn rail_section(count: usize) -> DetailSection {
        DetailSection::RelationshipRail(DetailRelationshipRail {
            id: "rail".to_string(),
            kind: DetailRailKind::Related,
            card_variant: DetailRailCardVariant::StillWide,
            activation_policy: DetailRailActivationPolicy::ActivateItem,
            carousel_key: None,
            title: "Related".to_string(),
            empty_message: Some("No related titles".to_string()),
            items: (0..count)
                .map(|index| DetailRailItem {
                    on_play: None,
                    badge: None,
                    progress: None,
                    selected: false,
                    id: format!("item-{index}"),
                    title: format!("Title {index}"),
                    subtitle: None,
                    artwork: DetailArtwork::None {
                        label: "No artwork".to_string(),
                    },
                    on_press: None,
                })
                .collect(),
        })
    }

    #[test]
    fn registered_rail_window_uses_detail_metrics_for_spacers() {
        let metrics = test_rail_metrics();
        let mut carousel_state = VirtualCarouselState::new_unscaled(
            12,
            456.0,
            CarouselConfig::detail_rail(metrics.card_width, metrics.gap),
        );

        carousel_state.set_scroll_x(metrics.stride * 2.0);
        let window = registered_rail_window(12, &carousel_state, metrics);

        assert_eq!(window.visible_range, 1..8);
        assert_eq!(window.item_width, metrics.card_width);
        assert_eq!(window.item_spacing, metrics.gap);
        assert_eq!(window.leading_spacer, metrics.stride);
        assert_eq!(window.trailing_spacer, 4.0 * metrics.stride);
    }

    #[test]
    fn registered_rail_window_right_aligned_end_has_no_trailing_spacer() {
        let metrics = test_rail_metrics();
        let mut carousel_state = VirtualCarouselState::new_unscaled(
            8,
            456.0,
            CarouselConfig::detail_rail(metrics.card_width, metrics.gap),
        );
        carousel_state
            .set_index_position(carousel_state.max_start_index() as f32);

        let window = registered_rail_window(8, &carousel_state, metrics);

        assert_eq!(carousel_state.scroll_x, carousel_state.max_scroll);
        assert_eq!(window.visible_range.end, 8);
        assert_eq!(window.trailing_spacer, 0.0);
    }

    #[test]
    fn overview_and_facts_share_side_by_side_panel_height() {
        let plan = layout_plan();
        let sizes = test_sizes();
        let overview = DetailSection::Overview(DetailOverviewSection {
            title: "Synopsis".to_string(),
            body: "A long synopsis establishes the review pressure for the side-by-side detail grid so the details panel does not collapse shorter than the copy block beside it.".to_string(),
        });
        let facts = DetailSection::Facts(DetailFactPanel {
            title: "Details".to_string(),
            facts: vec![DetailFact::neutral("Runtime", "42 min")],
        });

        let matched_height = matched_overview_fact_panel_height(
            &[&overview, &facts],
            &plan,
            &sizes,
        )
        .expect("overview and facts should height-match");
        let expected_height = overview_panel_height(
            match &overview {
                DetailSection::Overview(section) => section,
                _ => unreachable!(),
            },
            &plan,
            &sizes,
            2,
        )
        .max(fact_panel_height(
            match &facts {
                DetailSection::Facts(section) => section,
                _ => unreachable!(),
            },
            &plan,
            &sizes,
        ))
        .max(plan.section_grid.panel_min_height);

        assert!((matched_height - expected_height).abs() < f32::EPSILON);

        let matched_stage_height = matched_stage_overview_fact_panel_height(
            &[&overview, &facts],
            &plan,
            &sizes,
        )
        .expect("stage overview and facts should height-match");
        let expected_stage_height = stage_overview_panel_height(
            match &overview {
                DetailSection::Overview(section) => section,
                _ => unreachable!(),
            },
            &plan,
            &sizes,
            2,
        )
        .max(stage_fact_panel_height(
            match &facts {
                DetailSection::Facts(section) => section,
                _ => unreachable!(),
            },
            &plan,
            &sizes,
        ))
        .max(plan.section_grid.panel_min_height);

        assert!(
            (matched_stage_height - expected_stage_height).abs() < f32::EPSILON
        );
        assert!(
            matched_overview_fact_panel_height(&[&overview], &plan, &sizes)
                .is_none()
        );
        assert!(
            matched_stage_overview_fact_panel_height(
                &[&overview],
                &plan,
                &sizes,
            )
            .is_none()
        );
    }

    #[test]
    fn foreground_surface_tokens_are_semantic_not_generic_panels() {
        let plan = layout_plan();
        let projection = detail_foreground_surface_tokens(
            &plan,
            DetailForegroundSurface::ProjectionShelf,
            DetailTone::Neutral,
        );
        let rail = detail_foreground_surface_tokens(
            &plan,
            DetailForegroundSurface::RailBand,
            DetailTone::Neutral,
        );
        let fact = detail_foreground_surface_tokens(
            &plan,
            DetailForegroundSurface::FactRibbon,
            DetailTone::Accent,
        );
        let metadata = detail_foreground_surface_tokens(
            &plan,
            DetailForegroundSurface::MetadataRibbon,
            DetailTone::Neutral,
        );
        let empty = detail_foreground_surface_tokens(
            &plan,
            DetailForegroundSurface::EmptyState,
            DetailTone::Muted,
        );

        assert_eq!(projection.border_width, 0.0);
        assert_eq!(rail.border_width, 0.0);
        assert_eq!(metadata.border_width, 0.0);
        assert!(projection.background.a > metadata.background.a);
        assert_ne!(projection.background, rail.background);
        assert_ne!(fact.background, rail.background);
        assert_eq!(empty.border_width, 0.0);
        assert!(empty.background.a > 0.0);
    }

    #[test]
    fn stage_section_render_state_selects_non_empty_and_empty_surfaces() {
        let facts = DetailSection::Facts(DetailFactPanel {
            title: "Facts".to_string(),
            facts: vec![DetailFact::neutral("Runtime", "42 min")],
        });
        let empty_facts = DetailSection::Facts(DetailFactPanel {
            title: "Facts".to_string(),
            facts: Vec::new(),
        });
        let cast = DetailSection::Cast(DetailCastSection {
            title: "Cast".to_string(),
            carousel_key: None,
            members: vec![DetailCastMember {
                on_press: None,
                selected: false,
                id: "performer".to_string(),
                name: "Performer".to_string(),
                role: Some("Lead".to_string()),
                artwork: DetailArtwork::None {
                    label: "No profile".to_string(),
                },
            }],
            empty_message: None,
        });
        let technical = DetailSection::Technical(DetailTechnicalSection {
            title: "Technical".to_string(),
            items: vec![DetailTechnicalItem {
                label: "Codec".to_string(),
                value: "AV1".to_string(),
                icon: None,
                tone: DetailTone::Neutral,
            }],
            empty_message: None,
        });
        let explicit_empty = DetailSection::Empty(DetailEmptyState {
            title: "No rows".to_string(),
            message: "Refresh the library.".to_string(),
            icon: None,
        });

        assert_eq!(
            detail_stage_section_render_state(&facts).surface,
            DetailForegroundSurface::FactRibbon
        );
        assert_eq!(
            detail_stage_section_render_state(&empty_facts).surface,
            DetailForegroundSurface::EmptyState
        );
        assert_eq!(
            detail_stage_section_render_state(&cast).surface,
            DetailForegroundSurface::CastBand
        );
        assert_eq!(
            detail_stage_section_render_state(&technical).surface,
            DetailForegroundSurface::TechnicalRibbon
        );
        assert_eq!(
            detail_stage_section_render_state(&rail_section(2)).surface,
            DetailForegroundSurface::RailBand
        );
        assert_eq!(
            detail_stage_section_render_state(&rail_section(0)).surface,
            DetailForegroundSurface::EmptyState
        );
        assert!(detail_stage_section_render_state(&explicit_empty).full_width);
        assert_eq!(
            detail_stage_section_render_state(&explicit_empty).surface,
            DetailForegroundSurface::EmptyState
        );
        assert!(detail_stage_section_render_state(&rail_section(1)).full_width);
    }

    #[test]
    fn missing_profiles_keep_the_carousel_stride_and_the_names() {
        let plan = layout_plan();
        let person = |n| DetailCastMember {
            on_press: None,
            selected: false,
            id: format!("member-{n}"),
            name: format!("Name {n}"),
            role: Some("Actor".to_owned()),
            artwork: DetailArtwork::Profile {
                media_uuid: uuid::Uuid::from_u128(n),
                image_id: None,
                alt: String::new(),
            },
        };
        let mut rail = DetailCastSection {
            title: "Cast".into(),
            carousel_key: None,
            members: vec![person(1), person(2)],
            empty_message: None,
        }
        .to_media_rail();
        let initials = deck_metrics(&rail, &plan);
        assert_eq!(initials.art_height, initials.art_width);
        assert_eq!(rail_art_corner(initials), initials.art_width / 2.);
        let DetailArtwork::Profile { image_id, .. } =
            &mut rail.items[1].artwork
        else {
            unreachable!()
        };
        *image_id = Some(uuid::Uuid::from_u128(42));
        let mixed = deck_metrics(&rail, &plan);
        assert_eq!(
            mixed,
            plan.rail.metrics_for(DetailRailCardVariant::Profile)
        );
        assert_eq!(initials.stride, mixed.stride);
        assert!(initials.scroll_height < mixed.scroll_height);
        assert_eq!(initials.text_zone_height, mixed.text_zone_height);
    }

    #[test]
    fn selected_portrait_reaches_the_edge_of_the_film_band() {
        use crate::domains::ui::connections::credits::SELECTED_PERSON;
        let plan = layout_plan();
        for (name, image_id) in [
            ("K.", None),
            ("A name that fills the space for a second line", None),
            ("K.", Some(uuid::Uuid::from_u128(42))),
            (
                "A name that fills the space for a second line",
                Some(uuid::Uuid::from_u128(42)),
            ),
        ] {
            let rail = DetailCastSection {
                title: "Cast".into(),
                carousel_key: None,
                members: vec![DetailCastMember {
                    id: "person".into(),
                    name: name.into(),
                    role: Some("Actor".into()),
                    artwork: DetailArtwork::Profile {
                        media_uuid: uuid::Uuid::from_u128(1),
                        image_id,
                        alt: name.into(),
                    },
                    on_press: None,
                    selected: true,
                }],
                empty_message: None,
            }
            .to_media_rail();
            let metrics = deck_metrics(&rail, &plan);
            let mut ui = iced_test::Simulator::new(view_media_rail_item(
                &rail,
                &rail.items[0],
                metrics,
                &plan,
                &test_sizes(),
                Priority::Visible,
            ));
            let card = ui
                .find(iced_test::selector::id(SELECTED_PERSON))
                .unwrap()
                .visible_bounds()
                .unwrap();
            assert!(
                (card.height - metrics.scroll_height).abs() < 1.,
                "{name} left a gap between the cast and the films at {card:?}",
            );
        }
    }

    #[test]
    fn a_wrapped_episode_title_keeps_its_metadata_aligned_with_a_short_one() {
        let DetailSection::RelationshipRail(mut rail) = rail_section(2) else {
            unreachable!()
        };
        rail.items[0].title = "Pilot".into();
        rail.items[1].title =
            "The Extremely Unusual Case of the Missing Episode".into();
        rail.items[0].subtitle = Some("S1 E1".into());
        rail.items[1].subtitle = Some("S1 E2".into());
        let rail = rail.to_media_rail();
        let plan = layout_plan();
        let sizes = test_sizes();
        let metrics = deck_metrics(&rail, &plan);
        let card = |i: usize| {
            view_media_rail_item(
                &rail,
                &rail.items[i],
                metrics,
                &plan,
                &sizes,
                Priority::Visible,
            )
        };
        let strip: Element<'static, UiMessage> = row![card(0), card(1)].into();
        let mut ui = iced_test::Simulator::new(strip);
        let first = ui.find("S1 E1").unwrap().visible_bounds().unwrap();
        let second = ui.find("S1 E2").unwrap().visible_bounds().unwrap();
        assert!(second.x > first.x);
        assert_eq!(first.y, second.y);
        assert!(
            first.height >= 13.
                && first.y + first.height <= metrics.card_height
        );
    }

    #[test]
    fn rail_shader_media_cards_reserve_bounded_text_zone() {
        let plan = layout_plan();
        let sizes = SizeProvider::new(ScalingContext::default());
        let still = DetailArtwork::still(
            uuid::Uuid::from_u128(1),
            Some(uuid::Uuid::from_u128(2)),
            "Episode still",
        );
        let profile = DetailArtwork::Profile {
            media_uuid: uuid::Uuid::from_u128(3),
            image_id: Some(uuid::Uuid::from_u128(4)),
            alt: "Cast profile".to_string(),
        };

        let still_metrics =
            plan.rail.metrics_for(DetailRailCardVariant::StillWide);
        let still_layout =
            rail_art_layout(DetailRailCardVariant::StillWide, still_metrics);
        let still_aspect = still_layout.width / still_layout.height;
        assert!((still_aspect - 16.0 / 9.0).abs() < 0.001);
        assert_eq!(still_layout.aspect, DetailArtAspect::Still);
        assert!(rail_item_uses_shader_text(
            DetailRailCardVariant::StillWide,
            &still
        ));
        assert!(
            still_metrics.text_zone_height
                >= sizes.scale(poster::SHADER_TEXT_ZONE_HEIGHT)
        );

        let profile_metrics =
            plan.rail.metrics_for(DetailRailCardVariant::Profile);
        let profile_layout =
            rail_art_layout(DetailRailCardVariant::Profile, profile_metrics);
        let profile_aspect = profile_layout.width / profile_layout.height;
        assert!((profile_aspect - 2.0 / 3.0).abs() < 0.001);
        assert_eq!(profile_layout.aspect, DetailArtAspect::Poster);
        assert!(rail_item_uses_shader_text(
            DetailRailCardVariant::Profile,
            &profile
        ));
        assert!(profile_metrics.text_zone_height > 0.0);
    }

    #[test]
    fn episode_card_and_play_button_keep_separate_pointer_and_keyboard_targets()
    {
        use crate::domains::ui::{
            playback_ui::PlaybackMessage, shell_ui::UiShellMessage,
        };
        use ferrex_model::{EpisodeID, MediaID};
        use iced::keyboard::key::Named;

        let DetailSection::RelationshipRail(mut rail) = rail_section(1) else {
            unreachable!()
        };
        let id = EpisodeID(uuid::Uuid::from_u128(71));
        let label = "Resume S1 E1 · 8:42";
        rail.items[0].on_press = Some(UiShellMessage::ViewEpisode(id).into());
        rail.items[0].on_play = Some((
            label.into(),
            PlaybackMessage::PlayMediaWithId(MediaID::Episode(id)).into(),
        ));
        let rail = rail.to_media_rail();
        let plan = layout_plan();
        let mut ui = iced_test::Simulator::new(view_media_rail_item(
            &rail,
            &rail.items[0],
            deck_metrics(&rail, &plan),
            &plan,
            &test_sizes(),
            Priority::Visible,
        ));
        ui.click("Title 0").unwrap();
        ui.tap_key(Named::Enter);
        ui.click(label).unwrap();
        ui.tap_key(Named::Space);
        ui.click("Title 0").unwrap();
        ui.tap_key(Named::Enter);
        let actions: Vec<_> = ui
            .into_messages()
            .filter_map(|message| match message {
                UiMessage::Shell(UiShellMessage::ViewEpisode(episode)) => {
                    Some(("inspect", episode))
                }
                UiMessage::Playback(PlaybackMessage::PlayMediaWithId(
                    MediaID::Episode(episode),
                )) => Some(("play", episode)),
                _ => None,
            })
            .collect();
        assert_eq!(
            actions,
            [
                ("inspect", id),
                ("inspect", id),
                ("play", id),
                ("play", id),
                ("inspect", id),
                ("inspect", id)
            ]
        );
    }

    #[test]
    fn control_shelf_action_modes_preserve_disabled_and_menu_behavior() {
        let pressable = DetailAction::primary("play", "Play", UiMessage::NoOp);
        let disabled = DetailAction::disabled("play", "Play");
        let menu = DetailAction::menu(
            "more",
            "More",
            vec![DetailActionMenuItem::new("Open", UiMessage::NoOp)],
        );

        assert_eq!(
            detail_action_surface_mode(&pressable),
            DetailActionSurfaceMode::Pressable
        );
        assert_eq!(
            detail_action_surface_mode(&disabled),
            DetailActionSurfaceMode::Disabled
        );
        assert_eq!(
            detail_action_surface_mode(&menu),
            DetailActionSurfaceMode::Menu
        );
    }

    #[test]
    fn metadata_render_groups_keep_neutral_values_inline() {
        let groups = metadata_render_groups(&[
            DetailMetadataPill::neutral("2024"),
            DetailMetadataPill::neutral("1h 42m"),
            DetailMetadataPill::playback_state(
                "33% watched",
                DetailTone::Accent,
            ),
            DetailMetadataPill::rating("★ 8.1"),
            DetailMetadataPill::source("From North TV", false),
        ]);

        assert_eq!(groups.inline_labels, vec!["2024", "1h 42m"]);
        assert_eq!(groups.chips.len(), 3);
        assert_eq!(groups.chips[2].label, "From North TV");
        assert_eq!(
            groups.chips[0].kind,
            super::super::DetailMetadataKind::PlaybackState
        );
        assert_eq!(
            groups.chips[1].kind,
            super::super::DetailMetadataKind::AudienceRating
        );
    }

    #[test]
    fn text_wrapping_honors_semantic_overflow_budgets() {
        assert_eq!(
            text_wrapping(DetailTextOverflow::SingleLineEllipsis, true),
            Wrapping::None
        );
        assert_eq!(
            text_wrapping(DetailTextOverflow::MultiLine { max_lines: 2 }, true),
            Wrapping::WordOrGlyph
        );
        assert_eq!(
            text_wrapping(DetailTextOverflow::HorizontalScroll, false),
            Wrapping::None
        );
    }
}
