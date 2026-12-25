//! Measured account navigation; the same content tree survives compact reflow.
use crate::{
    domains::{
        auth::permissions::StatePermissionExt,
        settings::{SettingsSection, workspace},
        ui::{messages::UiMessage, settings_ui::SettingsUiMessage, theme},
    },
    state::State,
};
use iced::{
    Element, Length,
    widget::{button, column, container, pick_list, scrollable, text},
};
fn sections(state: &State) -> Vec<SettingsSection> {
    let p = state.permission_checker();
    let mut s = SettingsSection::user_sections().to_vec();
    if p.can_manage_libraries() || p.can_scan_libraries() {
        s.push(SettingsSection::Libraries);
    }
    if p.can_manage_users() {
        s.push(SettingsSection::Users);
    }
    if workspace::broad_admin(state) {
        s.push(SettingsSection::Server);
    }
    s
}
pub fn build_settings_sidebar(
    state: &State,
    active: SettingsSection,
) -> Element<'_, UiMessage> {
    use crate::domains::ui::{
        views::components::primitives::{
            ControlRole, ControlState, ControlStyle,
        },
        widgets::keyboard_action::keyboard_action_with_id,
    };
    use iced::widget::{Space, row};

    let sizes = &state.domains.ui.state.size_provider;
    let accent = theme::design_accent();
    let mut c = column![
        container(
            text("Account & settings")
                .font(super::heading())
                .size(sizes.font.body)
        )
        .padding([sizes.spacing.sm, sizes.scale(10.)]),
    ]
    .spacing(sizes.spacing.xs)
    .padding([sizes.spacing.md, sizes.scale(12.)]);
    for section in sections(state) {
        let selected = section == active;
        let label = text(section.label()).size(sizes.font.body);
        let mark = container(
            Space::new()
                .width(sizes.scale(3.))
                .height(sizes.font.body_lg),
        )
        .style(move |_| container::Style {
            background: selected.then_some(accent.into()),
            ..Default::default()
        });
        let b = button(
            row![
                mark,
                if selected {
                    label.font(super::heading())
                } else {
                    label
                }
            ]
            .align_y(iced::Alignment::Center)
            .spacing(sizes.scale(10.)),
        )
        .width(Length::Fill)
        .padding(sizes.scale(10.))
        .style(
            ControlStyle::desktop(sizes)
                .button(ControlRole::Quiet, ControlState::default()),
        );
        let entry: Element<'_, UiMessage> =
            if state.domains.settings.workspace.busy {
                b.into()
            } else {
                let msg: UiMessage =
                    SettingsUiMessage::NavigateToSection(section).into();
                keyboard_action_with_id(
                    b.on_press(msg.clone()),
                    msg,
                    sizes.scale,
                    format!("settings-section-{section:?}"),
                )
            };
        c = c.push(entry);
    }
    if crate::domains::console::may_open(state) {
        let name = text("Server console").size(sizes.font.body);
        let open: UiMessage = SettingsUiMessage::OpenConsole.into();
        let control = button(name)
            .width(Length::Fill)
            .padding([sizes.scale(10.), sizes.scale(23.)])
            .style(
                ControlStyle::desktop(sizes)
                    .button(ControlRole::Quiet, ControlState::default()),
            )
            .on_press(open.clone());
        c = c.push(keyboard_action_with_id(
            control,
            open,
            sizes.scale,
            "settings-console",
        ));
    }
    container(scrollable(c).id("settings-navigation"))
        .width(sizes.scale(208.))
        .height(Length::Fill)
        .style(|_| container::Style {
            background: Some(theme::MediaServerTheme::CARD_BG.into()),
            ..Default::default()
        })
        .into()
}
pub fn build_settings_layout<'a>(
    state: &'a State,
    active: SettingsSection,
    content: Element<'a, UiMessage>,
) -> Element<'a, UiMessage> {
    let sizes = &state.domains.ui.state.size_provider;
    let viewport =
        sizes.viewport(state.window_size.width, state.window_size.height);
    let location = workspace::location(state);
    // Libraries list/form own their scrollables; never add a nested scroller.
    let content = if active != SettingsSection::Libraries
        && location.scroll_id().is_some()
    {
        let scroller = scrollable(content).height(Length::Fill);
        let scroller = if active == SettingsSection::Playback {
            scroller.style(|theme, status| {
                let mut style = scrollable::default(theme, status);
                style.container.background = Some(iced::Background::Color(
                    theme::MediaServerTheme::SURFACE_DIM,
                ));
                style
            })
        } else {
            scroller
        };
        workspace::track_viewport(state, location, scroller).into()
    } else {
        content
    };
    let short = super::compact_height(state);
    let area = container(
        column![
            if let Some(error) = &state.domains.settings.preferences.error {
                text(error).size(sizes.font.caption)
            } else {
                text("").size(1)
            },
            content
        ]
        .spacing(4),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .padding(if short {
        sizes.spacing.xs
    } else {
        sizes.scale(12.)
    });
    let compact = viewport.design_width < 820. || viewport.design_height < 500.;
    // Keep the content at the same tree position while navigation reflows so
    // Iced retains the form focus and scroll offset across live resizes.
    let selector: Element<'a, UiMessage> = if compact {
        container(
            crate::domains::ui::widgets::pick_list_scope::dismiss_on_escape(
                "settings-section-selector",
                pick_list(sections(state), Some(active), |s| {
                    SettingsUiMessage::NavigateToSection(s).into()
                })
                .style(theme::PickList::style())
                .menu_style(theme::PickList::menu())
                .text_size(sizes.font.body)
                .padding(sizes.scale(10.))
                .width(Length::Fill),
            ),
        )
        .padding([if short { 0.0 } else { sizes.spacing.sm }, sizes.scale(12.)])
        .into()
    } else {
        container(iced::widget::Space::new()).height(0).into()
    };
    let navigation: Element<'a, UiMessage> = if compact {
        container(iced::widget::Space::new()).width(0).into()
    } else {
        build_settings_sidebar(state, active)
    };
    iced::widget::Column::from_vec(vec![
        selector,
        iced::widget::Row::from_vec(vec![navigation, area.into()])
            .width(Length::Fill)
            .height(Length::Fill)
            .into(),
    ])
    .width(Length::Fill)
    .height(Length::Fill)
    .into()
}
