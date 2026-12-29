//! The same polished edge for a person's portrait, the heading and the shelf
//! beneath it. Only the backing blends with the stage. Artwork, captions and
//! controls still render once at full opacity.
use super::art::signal;
use crate::{
    common::ui_utils::icon_text_with_size, domains::ui::messages::UiMessage,
};
use ferrex_player_kit::{tone, word};
use iced::{
    Alignment, Background, Border, Color, Element, Length, Radians, Shadow,
    Vector,
    gradient::Linear,
    widget::{Space, Text, column, container, row, stack},
};
use lucide_icons::Icon;

fn horizontal() -> Linear {
    Linear::new(Radians::PI / 2.)
}

// The moving and settled drawer share the same highlight.
pub(super) fn edge(top: bool) -> Background {
    let white = Color::WHITE.scale_alpha(if top { 1. } else { 0.62 });
    let light = horizontal()
        .add_stop(0., white.scale_alpha(0.38))
        .add_stop(0.2, white.scale_alpha(0.78))
        .add_stop(0.52, signal().scale_alpha(if top { 0.36 } else { 0.2 }))
        .add_stop(0.82, white.scale_alpha(0.16))
        .add_stop(1., white.scale_alpha(0.42));
    Background::Gradient(light.into())
}

pub(crate) fn heading<'a>(title: Text<'a>, s: f32) -> Element<'a, UiMessage> {
    let rule = container(Space::new())
        .width(Length::Fill)
        .height(s.max(1.))
        .style(|_| {
            let ink = word::soft();
            let fade = horizontal()
                .add_stop(0., ink.scale_alpha(0.38))
                .add_stop(1., ink.scale_alpha(0.));
            container::background(Background::Gradient(fade.into()))
        });
    row![title, rule]
        .width(Length::Fill)
        .spacing(12. * s)
        .align_y(Alignment::Center)
        .into()
}

pub(crate) fn band<'a>(
    body: Element<'a, UiMessage>,
    s: f32,
    inset: f32,
) -> Element<'a, UiMessage> {
    let seam = |top| {
        container(Space::new())
            .width(Length::Fill)
            .height(s.max(1.))
            .style(move |_| container::background(edge(top)))
    };
    let light = container(body)
        .width(Length::Fill)
        .padding([14. * s, inset])
        .style(|_| {
            let white = Color::WHITE;
            // WGPU blends in linear light. A small reflection here keeps
            // the metadata readable even where the highlight crosses it.
            let glint = Linear::new(Radians(1.96))
                .add_stop(0., white.scale_alpha(0.018))
                .add_stop(0.35, white.scale_alpha(0.004))
                .add_stop(0.36, white.scale_alpha(0.))
                .add_stop(0.68, white.scale_alpha(0.))
                .add_stop(0.81, white.scale_alpha(0.009))
                .add_stop(1., white.scale_alpha(0.));
            container::background(Background::Gradient(glint.into()))
        });
    container(column![seam(true), light, seam(false)])
        .width(Length::Fill)
        .style(move |_| {
            let tint = horizontal()
                .add_stop(0., tone::raised().scale_alpha(0.60))
                .add_stop(0.5, tone::panel().scale_alpha(0.48))
                .add_stop(1., tone::canvas().scale_alpha(0.58));
            container::Style {
                background: Some(Background::Gradient(tint.into())),
                shadow: Shadow {
                    color: Color::BLACK.scale_alpha(0.22),
                    offset: Vector::new(0., 3. * s),
                    blur_radius: 8. * s,
                },
                ..Default::default()
            }
        })
        .into()
}

/// Stay inside the image so the carousel never clips an outer ring. Use the
/// picture's own corner for round monograms and rectangular headshots alike.
pub(crate) fn rim<'a>(
    size: (f32, f32),
    corner: f32,
    selected: bool,
    s: f32,
    focus: Option<Border>,
) -> Element<'a, UiMessage> {
    let light =
        container(Space::new())
            .width(size.0)
            .height(size.1)
            .style(move |_| {
                let glint = Linear::new(Radians(2.35))
                    .add_stop(0., Color::WHITE.scale_alpha(0.034))
                    .add_stop(0.48, Color::WHITE.scale_alpha(0.))
                    .add_stop(1., tone::canvas().scale_alpha(0.12));
                // The focus ring belongs underneath the arrow, even when the
                // remote returns to the selected portrait from the film row.
                let mut border = focus.unwrap_or_else(|| Border {
                    color: if selected {
                        signal()
                    } else {
                        Color::WHITE.scale_alpha(0.36)
                    },
                    width: if selected { 2.5 * s } else { s.max(1.) },
                    ..Default::default()
                });
                border.radius = corner.into();
                container::Style {
                    background: Some(Background::Gradient(glint.into())),
                    border,
                    ..Default::default()
                }
            });
    let mut layers = stack![light];
    if selected {
        let badge = (24. * s).min(size.0 * 0.32);
        let dot = container(
            icon_text_with_size(Icon::ChevronDown, badge * 0.65)
                .color(tone::canvas()),
        )
        .center(badge)
        .style(move |_| container::Style {
            background: Some(signal().into()),
            border: Border {
                color: tone::canvas(),
                width: 1.5 * s,
                radius: (badge / 2.).into(),
            },
            ..Default::default()
        });
        layers = layers.push(
            container(dot)
                .align_right(size.0)
                .align_bottom(size.1)
                .padding(2. * s),
        );
    }
    layers.into()
}

#[test]
fn glass_transmits_the_stage_without_dimming_the_foreground() {
    use crate::testing::stage::Stage;
    let mut stage = Stage::new(120., 60.);
    let mut sample = |backdrop: Color| {
        let content = container(Space::new())
            .width(44.)
            .height(30.)
            .style(|_| container::background(Color::WHITE));
        let drawer = container(band(content.into(), 1., 0.))
            .style(move |_| container::background(backdrop));
        let frame = stage.draw(drawer.into());
        let green = |x: usize| frame[4 * (30 * 120 + x) + 1];
        assert_eq!(green(20), 255);
        // Check the leading highlight and the clear area separately.
        (frame[4 * (8 * 120 + 8) + 1], green(90))
    };
    let (reflection, dark) = sample(Color::BLACK);
    let (_, bright) = sample(Color::WHITE);
    assert!(
        reflection < 64,
        "reflection over black reached {reflection}"
    );
    let transmission = bright.saturating_sub(dark);
    assert!((40..=220).contains(&transmission), "{dark} to {bright}");
}
