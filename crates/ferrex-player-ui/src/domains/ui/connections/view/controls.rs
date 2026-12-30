use super::*;

fn action_icon(command: &Command) -> Option<Icon> {
    Some(match command {
        Command::Back => Icon::ArrowLeft,
        Command::Close => Icon::X,
        Command::Refresh => Icon::RefreshCw,
        Command::More => Icon::ChevronDown,
        Command::Keyboard => Icon::Keyboard,
        Command::Search => Icon::Search,
        Command::Read(r) => match r.view {
            ConnectionView::Profile => Icon::User,
            ConnectionView::Choose => Icon::Search,
            ConnectionView::Credits => Icon::Users,
            ConnectionView::Filters => Icon::SlidersHorizontal,
            ConnectionView::Following => Icon::Bookmark,
            ConnectionView::Trace => Icon::Waypoints,
            _ => Icon::ArrowRight,
        },
        Command::Change(v) if v.follow => Icon::Bookmark,
        Command::Change(_) => Icon::Check,
        Command::Turn | Command::Open(_) | Command::Section(_) => return None,
    })
}

/// Television has controls of its own, made to be read from the couch.
fn look(state: &State) -> ControlStyle {
    let sizes = &state.domains.ui.state.size_provider;
    if state.interface_mode.is_tenfoot() {
        ControlStyle::couch(sizes)
    } else {
        ControlStyle::desktop(sizes)
    }
}

/// The page itself knows where the keyboard or the remote is.
fn focus(focused: bool) -> ControlState {
    ControlState {
        focused,
        ..Default::default()
    }
}

pub(super) fn key<'a>(
    state: &State,
    label: &'a str,
    focused: bool,
    press: Message,
    scale: f32,
) -> iced::widget::Button<'a, UiMessage> {
    button(container(label_text(label, 15. * scale)).center_x(Length::Fill))
        .on_press(press.into())
        .style(look(state).button(ControlRole::Secondary, focus(focused)))
}

/// An end of the bar, as tall as the bar.
pub(super) fn cell<'a>(
    state: &State,
    p: &'a Panel,
    i: usize,
    s: f32,
) -> Element<'a, UiMessage> {
    let (label, command) = &p.page.choices[i];
    let role = ControlRole::Quiet;
    let sign = action_icon(command);
    let contents = row![]
        .push(sign.map(|icon| icon_text_with_size(icon, 16. * s)))
        .push(body(label, 15. * s).font(role.font()))
        .spacing(8. * s)
        .align_y(Alignment::Center);
    container(
        button(container(contents).center_y(Length::Fill))
            .height(Length::Fill)
            .padding([0., 14. * s])
            .on_press(Message::Press(p.nonce, i).into())
            .style(look(state).button(role, focus(p.trail.focus == i))),
    )
    .id(control_id(i))
    .into()
}

pub(super) fn control<'a>(
    state: &State,
    p: &'a Panel,
    i: usize,
    s: f32,
    fill: bool,
) -> Element<'a, UiMessage> {
    action(state, p, i, s, fill, 0.)
}

fn action<'a>(
    state: &State,
    p: &'a Panel,
    i: usize,
    s: f32,
    fill: bool,
    bottom: f32,
) -> Element<'a, UiMessage> {
    let (label, command) = &p.page.choices[i];
    let role = match command {
        Command::Search => ControlRole::Primary,
        Command::Open(_) | Command::Refresh => ControlRole::Secondary,
        _ => ControlRole::Quiet,
    };
    let mut contents = row![].spacing(8. * s).align_y(Alignment::Center);
    let mut selected = false;
    if let Command::Section(section) = command {
        selected = p.trail.section == *section;
        contents = contents.push(
            text(format!("{:02}", section + 1))
                .font(role.font())
                .size(13. * s)
                .color(if selected { live() } else { word::dim() }),
        );
    } else if let Some(icon) = action_icon(command) {
        contents = contents.push(icon_text_with_size(icon, 16. * s));
    }
    let width = if fill { Length::Fill } else { Length::Shrink };
    if let Command::Section(index) = command
        && let Some(primary) = p.page.sections[*index].shared.first()
    {
        contents = contents.push(cards::facts(&primary.facts, s, false, true));
    } else {
        contents =
            contents.push(body(label, 15. * s).font(role.font()).width(width));
    }
    if selected {
        let sign = icon_text_with_size(Icon::ChevronRight, 16. * s);
        contents = contents.push(sign.color(live()));
    }
    let style = look(state).button(role, focus(p.trail.focus == i));
    // A row of the index goes from edge to edge. Its words begin where those
    // above it do.
    let padding = if fill { [8., space::EDGE] } else { [10., 11.] };
    let control = button(contents)
        .width(width)
        .padding(padding.map(|room| room * s))
        .on_press(Message::Press(p.nonce, i).into())
        .style(move |theme, status| {
            let style = style(theme, status);
            // What is chosen shows on the surface below it.
            let background = style.background.filter(|_| !selected);
            button::Style {
                background,
                ..style
            }
        });
    let kit = Kit::new(s);
    let paint = if selected {
        let mark = Mark::new(Side::Left, kit.px(3.), kit.mark());
        Paint::fill(tone::selected()).mark(Some(mark))
    } else {
        Paint::none()
    };
    container(surface(paint, control).width(width))
        .width(width)
        .padding(iced::Padding::default().bottom(bottom))
        .id(control_id(i))
        .into()
}

pub(super) fn buttons<'a>(
    state: &State,
    p: &'a Panel,
    range: std::ops::Range<usize>,
    s: f32,
) -> Element<'a, UiMessage> {
    action_row(state, p, range, s, 0.)
}

// Include the panel inset in the measured focus rectangle to leave space
// below the selected control when it scrolls into view.
pub(super) fn action_row<'a>(
    state: &State,
    p: &'a Panel,
    range: std::ops::Range<usize>,
    s: f32,
    bottom: f32,
) -> Element<'a, UiMessage> {
    let mut actions = row![].spacing(5. * s);
    for i in range {
        actions = actions.push(action(state, p, i, s, false, bottom));
    }
    actions.wrap().into()
}
