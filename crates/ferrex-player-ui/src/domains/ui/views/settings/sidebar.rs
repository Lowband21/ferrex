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
    let fonts = state.domains.ui.state.size_provider.font;
    let mut c = column![text("Account & settings").size(fonts.body_lg)]
        .spacing(6)
        .padding(12);
    for section in sections(state) {
        let b = button(text(section.label()).size(fonts.caption))
            .width(Length::Fill)
            .padding([10, 12])
            .style(if section == active {
                theme::Button::Primary.style()
            } else {
                theme::Button::Secondary.style()
            });
        c = c.push(if state.domains.settings.workspace.busy {
            b
        } else {
            b.on_press(SettingsUiMessage::NavigateToSection(section).into())
        });
    }
    container(scrollable(c).id("settings-navigation"))
        .width(state.domains.ui.state.size_provider.scale(200.))
        .height(Length::Fill)
        .style(theme::Container::Card.style())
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
                .text_size(sizes.font.caption)
                .padding(10)
                .width(Length::Fill),
            ),
        )
        .padding([if short { 0.0 } else { 8.0 }, 12.0])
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
