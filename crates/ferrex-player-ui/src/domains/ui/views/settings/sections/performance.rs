//! Performance section view
//!
//! Renders the performance settings section content including:
//! - Grid Scrolling: Kinetic scrolling parameters
//! - Carousel Motion: Carousel navigation parameters
//! - Snap Animations: Snap behavior timing
//! - Animation Effects: Visual feedback timing
//! - GPU/Memory: Texture loading and prefetch

use iced::widget::{
    Space, column, container, responsive, row, scrollable, slider, text,
};
use iced::{Element, Length};
use std::ops::RangeInclusive;

use crate::domains::ui::messages::UiMessage;
use crate::domains::ui::settings_ui::RuntimeConfigMessage;
use crate::domains::ui::theme::{self, MediaServerTheme};
use crate::domains::ui::widgets::setting_controls::setting_section;
use crate::infra::design_tokens::FontTokens;
use crate::infra::units::ByteSize;
use crate::state::State;

/// Render the performance settings section
pub fn view_performance_section<'a>(
    state: &'a State,
) -> Element<'a, UiMessage> {
    responsive(move |bounds| performance_controls(state, bounds.width)).into()
}

fn performance_controls(state: &State, width: f32) -> Element<'_, UiMessage> {
    let config = &state.runtime_config;
    let fonts = state.domains.ui.state.size_provider.font;

    let content_width = (width.min(1100.0) - 40.0).max(0.0);
    let columns = ((content_width + 24.0) / (fonts.caption * 14.0 + 24.0))
        .floor()
        .clamp(1.0, 3.0) as usize;
    let setting_row = |controls| control_group(controls, columns);
    let mut content = column![].spacing(24).padding(20).max_width(1100);

    // ========== GRID SCROLLING ==========
    content = content.push(setting_section(
        "Grid Scrolling",
        Some("Keyboard navigation in the library grid"),
        fonts,
    ));

    content = content.push(setting_row(vec![
        setting_slider_u64(
            "Debounce",
            config.scroll_debounce_ms(),
            10..=200,
            "ms",
            |v| RuntimeConfigMessage::ScrollDebounce(v).into(),
            fonts,
        ),
        setting_slider(
            "Base Velocity",
            config.scroll_base_velocity(),
            0.5..=5.0,
            "rows/s",
            1,
            |v| RuntimeConfigMessage::ScrollBaseVelocity(v).into(),
            fonts,
        ),
        setting_slider(
            "Max Velocity",
            config.scroll_max_velocity(),
            2.0..=20.0,
            "rows/s",
            1,
            |v| RuntimeConfigMessage::ScrollMaxVelocity(v).into(),
            fonts,
        ),
    ]));

    content = content.push(setting_row(vec![
        setting_slider_u64(
            "Decay Time",
            config.scroll_decay_tau_ms(),
            50..=500,
            "ms",
            |v| RuntimeConfigMessage::ScrollDecayTau(v).into(),
            fonts,
        ),
        setting_slider_u64(
            "Ramp Duration",
            config.scroll_ramp_ms(),
            100..=2000,
            "ms",
            |v| RuntimeConfigMessage::ScrollRamp(v).into(),
            fonts,
        ),
        setting_slider(
            "Boost Multiplier",
            config.scroll_boost_multiplier(),
            1.0..=5.0,
            "x",
            1,
            |v| RuntimeConfigMessage::ScrollBoost(v).into(),
            fonts,
        ),
    ]));

    content = content.push(Space::new().height(12));

    // ========== CAROUSEL MOTION ==========
    content = content.push(setting_section(
        "Carousel Motion",
        Some("Horizontal navigation in detail views"),
        fonts,
    ));

    content = content.push(setting_row(vec![
        setting_slider(
            "Base Velocity",
            config.carousel_base_velocity(),
            0.5..=5.0,
            "items/s",
            1,
            |v| RuntimeConfigMessage::CarouselBaseVelocity(v).into(),
            fonts,
        ),
        setting_slider(
            "Max Velocity",
            config.carousel_max_velocity(),
            2.0..=20.0,
            "items/s",
            1,
            |v| RuntimeConfigMessage::CarouselMaxVelocity(v).into(),
            fonts,
        ),
        setting_slider_u64(
            "Decay Time",
            config.carousel_decay_tau_ms(),
            50..=500,
            "ms",
            |v| RuntimeConfigMessage::CarouselDecayTau(v).into(),
            fonts,
        ),
    ]));

    content = content.push(setting_row(vec![
        setting_slider_u64(
            "Ramp Duration",
            config.carousel_ramp_ms(),
            100..=2000,
            "ms",
            |v| RuntimeConfigMessage::CarouselRamp(v).into(),
            fonts,
        ),
        setting_slider(
            "Boost Multiplier",
            config.carousel_boost_multiplier(),
            1.0..=5.0,
            "x",
            1,
            |v| RuntimeConfigMessage::CarouselBoost(v).into(),
            fonts,
        ),
    ]));

    content = content.push(Space::new().height(12));

    // ========== SNAP ANIMATIONS ==========
    content = content.push(setting_section(
        "Snap Animations",
        Some("Scroll snapping behavior timing"),
        fonts,
    ));

    content = content.push(setting_row(vec![
        setting_slider_u64(
            "Item Snap",
            config.snap_item_duration_ms(),
            50..=500,
            "ms",
            |v| RuntimeConfigMessage::SnapItemDuration(v).into(),
            fonts,
        ),
        setting_slider_u64(
            "Page Snap",
            config.snap_page_duration_ms(),
            100..=800,
            "ms",
            |v| RuntimeConfigMessage::SnapPageDuration(v).into(),
            fonts,
        ),
        setting_slider_u64(
            "Hold Threshold",
            config.snap_hold_threshold_ms(),
            50..=500,
            "ms",
            |v| RuntimeConfigMessage::SnapHoldThreshold(v).into(),
            fonts,
        ),
    ]));

    content = content.push(setting_row(vec![setting_slider(
        "Snap Epsilon",
        config.snap_epsilon_fraction(),
        0.001..=0.1,
        "",
        3,
        |v| RuntimeConfigMessage::SnapEpsilon(v).into(),
        fonts,
    )]));

    content = content.push(Space::new().height(12));

    // ========== ANIMATION EFFECTS ==========
    content = content.push(setting_section(
        "Animation Effects",
        Some("Visual feedback and transitions"),
        fonts,
    ));

    // Preserve stored hover tuning while enlargement is disabled.
    if crate::infra::constants::layout::animation::POSTER_HOVER_ZOOM
        || state.interface_mode.is_tenfoot()
    {
        content = content.push(setting_row(vec![
            setting_slider(
                "Hover Scale",
                config.animation_hover_scale(),
                1.0..=1.2,
                "x",
                2,
                |v| RuntimeConfigMessage::HoverScale(v).into(),
                fonts,
            ),
            setting_slider_u64(
                "Hover Transition",
                config.animation_hover_transition_ms(),
                50..=500,
                "ms",
                |v| RuntimeConfigMessage::HoverTransition(v).into(),
                fonts,
            ),
            setting_slider_u64(
                "Scale Down Delay",
                config.animation_hover_scale_down_delay_ms(),
                0..=500,
                "ms",
                |v| RuntimeConfigMessage::HoverScaleDownDelay(v).into(),
                fonts,
            ),
        ]));
    }

    content = content.push(setting_row(vec![
        setting_slider_u64(
            "Default Duration",
            config.animation_default_duration_ms(),
            50..=500,
            "ms",
            |v| RuntimeConfigMessage::AnimationDuration(v).into(),
            fonts,
        ),
        setting_slider_u64(
            "Initial Fade",
            config.animation_texture_fade_initial_ms(),
            0..=500,
            "ms",
            |v| RuntimeConfigMessage::TextureFadeInitial(v).into(),
            fonts,
        ),
        setting_slider_u64(
            "Texture Fade",
            config.animation_texture_fade_ms(),
            50..=500,
            "ms",
            |v| RuntimeConfigMessage::TextureFade(v).into(),
            fonts,
        ),
    ]));

    content = content.push(Space::new().height(12));

    // ========== GPU/MEMORY ==========
    content = content.push(setting_section(
        "GPU & Memory",
        Some("Texture loading and caching"),
        fonts,
    ));

    content = content.push(setting_row(vec![
        setting_slider_usize(
            "Prefetch Above",
            config.prefetch_rows_above(),
            0..=10,
            "rows",
            |v| RuntimeConfigMessage::PrefetchRowsAbove(v).into(),
            fonts,
        ),
        setting_slider_usize(
            "Prefetch Below",
            config.prefetch_rows_below(),
            0..=10,
            "rows",
            |v| RuntimeConfigMessage::PrefetchRowsBelow(v).into(),
            fonts,
        ),
        setting_slider_u64(
            "Keep Alive",
            config.keep_alive_ms(),
            1000..=30000,
            "ms",
            |v| RuntimeConfigMessage::KeepAlive(v).into(),
            fonts,
        ),
    ]));

    content = content.push(setting_row(vec![
        setting_slider_usize(
            "Carousel Prefetch",
            config.carousel_prefetch_items(),
            1..=20,
            "items",
            |v| RuntimeConfigMessage::CarouselPrefetch(v).into(),
            fonts,
        ),
        setting_slider_usize(
            "Carousel Background",
            config.carousel_background_items(),
            1..=10,
            "items",
            |v| RuntimeConfigMessage::CarouselBackground(v).into(),
            fonts,
        ),
    ]));

    content = content.push(Space::new().height(12));

    // ========== IMAGE CACHE ==========
    content = content.push(setting_section(
        "Image Cache",
        Some("On-disk cache + bounded RAM for images"),
        fonts,
    ));

    let ram_mib = config.image_cache_ram_max_bytes().as_mib();
    let disk_mib = config.image_cache_disk_max_bytes().as_mib();

    content = content.push(setting_row(vec![
        setting_slider_u64(
            "RAM Max",
            ram_mib as u64,
            256..=8192,
            "MiB",
            |v| {
                RuntimeConfigMessage::ImageCacheRamMax(ByteSize::from_mib(v))
                    .into()
            },
            fonts,
        ),
        setting_slider_u64(
            "Disk Max",
            disk_mib as u64,
            1024..=65536,
            "MiB",
            |v| {
                RuntimeConfigMessage::ImageCacheDiskMax(ByteSize::from_mib(v))
                    .into()
            },
            fonts,
        ),
        setting_slider_u64(
            "Disk TTL",
            config.image_cache_disk_ttl_days(),
            1..=90,
            "days",
            |v| RuntimeConfigMessage::ImageCacheDiskTtlDays(v).into(),
            fonts,
        ),
    ]));

    // Wrap in scrollable for long content
    let scrollable_content =
        scrollable(content)
            .id("settings-performance")
            .on_scroll(|viewport| crate::domains::ui::settings_ui::SettingsUiMessage::PerformanceScrolled(viewport.absolute_offset().y).into())
            .height(Length::Fill)
            .style(|theme, status| {
                let mut style = scrollable::default(theme, status);
                style.container.background = Some(iced::Background::Color(
                    MediaServerTheme::SURFACE_DIM,
                ));
                style
            });

    container(scrollable_content)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(theme::Container::Default.style())
        .into()
}

// Each control keeps its label, value and slider in one column. Available
// width and the actual font size decide how many controls share a row.
fn control_group(
    controls: Vec<Element<'static, UiMessage>>,
    columns: usize,
) -> Element<'static, UiMessage> {
    let mut remaining = controls.into_iter();
    let mut group = column![].spacing(20);
    loop {
        let controls: Vec<_> = remaining.by_ref().take(columns).collect();
        if controls.is_empty() {
            break;
        }
        let count = controls.len();
        let mut line = row(controls).spacing(24).width(Length::Fill);
        for _ in count..columns {
            line = line.push(Space::new().width(Length::Fill));
        }
        group = group.push(line);
    }
    group.width(Length::Fill).into()
}

fn slider_control(
    label: &'static str,
    value: String,
    control: Element<'static, UiMessage>,
    fonts: FontTokens,
) -> Element<'static, UiMessage> {
    column![
        text(label)
            .size(fonts.caption)
            .color(MediaServerTheme::TEXT_SECONDARY),
        text(value)
            .size(fonts.small)
            .color(MediaServerTheme::TEXT_PRIMARY),
        control,
    ]
    .spacing(6)
    .width(Length::Fill)
    .into()
}

fn setting_slider(
    label: &'static str,
    value: f32,
    range: RangeInclusive<f32>,
    unit: &'static str,
    decimals: usize,
    on_change: impl Fn(f32) -> UiMessage + 'static,
    fonts: FontTokens,
) -> Element<'static, UiMessage> {
    slider_control(
        label,
        format!("{value:.decimals$} {unit}"),
        slider(range, value, on_change)
            .step(0.01)
            .width(Length::Fill)
            .style(theme::Slider::style())
            .into(),
        fonts,
    )
}
fn setting_slider_u64(
    label: &'static str,
    value: u64,
    range: RangeInclusive<u64>,
    unit: &'static str,
    on_change: impl Fn(u64) -> UiMessage + 'static,
    fonts: FontTokens,
) -> Element<'static, UiMessage> {
    slider_control(
        label,
        format!("{value} {unit}"),
        slider(
            *range.start() as f32..=*range.end() as f32,
            value as f32,
            move |v| on_change(v as u64),
        )
        .step(1.0)
        .width(Length::Fill)
        .style(theme::Slider::style())
        .into(),
        fonts,
    )
}
fn setting_slider_usize(
    label: &'static str,
    value: usize,
    range: RangeInclusive<usize>,
    unit: &'static str,
    on_change: impl Fn(usize) -> UiMessage + 'static,
    fonts: FontTokens,
) -> Element<'static, UiMessage> {
    slider_control(
        label,
        format!("{value} {unit}"),
        slider(
            *range.start() as f32..=*range.end() as f32,
            value as f32,
            move |v| on_change(v as usize),
        )
        .step(1.0)
        .width(Length::Fill)
        .style(theme::Slider::style())
        .into(),
        fonts,
    )
}
