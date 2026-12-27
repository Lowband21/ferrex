use super::*;

fn action_icon(command: &Command) -> Option<Icon> {
    Some(match command {
        Command::Back => Icon::ArrowLeft,
        Command::Close => Icon::X,
        Command::Refresh => Icon::RefreshCw,
        Command::Keyboard => Icon::Keyboard,
        Command::Search => Icon::Search,
        Command::Read(r) => match r.view {
            ConnectionView::Choose => Icon::Search,
            ConnectionView::Credits => Icon::Users,
            ConnectionView::Filters => Icon::SlidersHorizontal,
            ConnectionView::Following => Icon::Bookmark,
            ConnectionView::Trace => Icon::Waypoints,
            _ => Icon::ArrowRight,
        },
        Command::Change(v) if v.follow => Icon::Bookmark,
        Command::Change(_) => Icon::Check,
        Command::Turn => Icon::FlipHorizontal,
        Command::Open(_) | Command::Section(_) => return None,
    })
}

fn style(
    focused: bool,
    selected: bool,
    primary: bool,
    scale: f32,
) -> impl Fn(&iced::Theme, button::Status) -> button::Style {
    move |theme, status| {
        let hover =
            matches!(status, button::Status::Hovered | button::Status::Pressed);
        let accent = theme.palette().primary;
        button::Style {
            background: Some(
                if focused {
                    accent
                } else if hover {
                    Color::from_rgb8(42, 69, 78)
                } else if primary {
                    MediaServerTheme::CARD_HOVER
                } else {
                    Color::TRANSPARENT
                }
                .into(),
            ),
            text_color: if focused {
                theme::accent_foreground(accent)
            } else if selected {
                ACCENT
            } else {
                INK
            },
            border: Border {
                radius: (8. * scale).into(),
                width: if focused {
                    1.8 * scale
                } else if hover {
                    1. * scale
                } else {
                    0.
                },
                color: if focused { INK } else { accent },
            },
            ..Default::default()
        }
    }
}

pub(super) fn key(
    label: &str,
    focused: bool,
    press: Message,
    scale: f32,
) -> iced::widget::Button<'_, UiMessage> {
    button(container(label_text(label, 15. * scale)).center_x(Length::Fill))
        .on_press(press.into())
        .style(style(focused, false, true, scale))
}

pub(super) fn control(
    p: &Panel,
    i: usize,
    s: f32,
    fill: bool,
) -> Element<'_, UiMessage> {
    action(p, i, s, fill, 0.)
}

fn action(
    p: &Panel,
    i: usize,
    s: f32,
    fill: bool,
    bottom: f32,
) -> Element<'_, UiMessage> {
    let (label, command) = &p.page.choices[i];
    let focused = p.trail.focus == i;
    let mut contents = row![].spacing(8. * s).align_y(Alignment::Center);
    let mut selected = false;
    if let Command::Section(section) = command {
        selected = p.trail.section == *section;
        contents = contents.push(
            text(format!("{:02}", section + 1))
                .font(bold())
                .size(13. * s),
        );
    } else if let Some(icon) = action_icon(command) {
        contents = contents.push(icon_text_with_size(icon, 16. * s));
    }
    let title = if p.turned == Some(i) {
        "Show poster"
    } else {
        label.as_str()
    };
    let width = if fill { Length::Fill } else { Length::Shrink };
    contents = contents.push(label_text(title, 15. * s).width(width));
    if selected {
        contents =
            contents.push(icon_text_with_size(Icon::ChevronRight, 16. * s));
    }
    let primary = matches!(
        command,
        Command::Open(_) | Command::Search | Command::Refresh
    );
    container(
        button(contents)
            .width(width)
            .padding([if fill { 8. } else { 10. } * s, 11. * s])
            .on_press(Message::Press(p.nonce, i).into())
            .style(style(focused, selected, primary, s)),
    )
    .width(width)
    .padding(iced::Padding::default().bottom(bottom))
    .id(control_id(i))
    .into()
}

pub(super) fn buttons(
    p: &Panel,
    range: std::ops::Range<usize>,
    s: f32,
) -> Element<'_, UiMessage> {
    action_row(p, range, s, 0.)
}

// Include the panel inset in the measured focus rectangle to leave space
// below the selected control when it scrolls into view.
pub(super) fn action_row(
    p: &Panel,
    range: std::ops::Range<usize>,
    s: f32,
    bottom: f32,
) -> Element<'_, UiMessage> {
    let mut actions = row![].spacing(5. * s);
    for i in range {
        actions = actions.push(action(p, i, s, false, bottom));
    }
    actions.wrap().into()
}
