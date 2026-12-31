//! Playback labels and controls for the buffered position and the live edge.
use super::*;
use iced::{
    Element, Length,
    widget::{column, container, row, slider},
};

pub(crate) fn titles(state: &State) -> Option<(String, Option<String>)> {
    let s = current(state)?;
    let air = s.status.air.as_ref()?;
    let at = wall_time(&s.status, s.position(state)).unwrap_or(air.now);
    let (now, next) = title_at(air, at);
    let station = if air.number.is_empty() {
        air.station.clone()
    } else {
        format!("{}  {}", air.number, air.station)
    };
    let title = if let Some(p) = now {
        let name = view::airing(p);
        if state.interface_mode.is_tenfoot() {
            format!("{station}   ·   {name}")
        } else {
            // The desktop player already names the station above the video.
            format!(
                "{} – {}    {name}",
                view::time(p.start),
                view::ending_label(p.start, p.end, p.end_inferred)
            )
        }
    } else if state.interface_mode.is_tenfoot() {
        station
    } else {
        "No listing at this time".to_owned()
    };
    let next = next.map(|p| {
        let phase = if s.on_air() == Some(p) {
            "Live now"
        } else {
            "Next"
        };
        format!("{phase}   {}   {}", view::time(p.start), p.title)
    });
    Some((title, next))
}

pub(crate) fn clocks(state: &State) -> Option<(String, String)> {
    let s = current(state)?;
    if !matches!(s.target, Tune::Channel { .. }) {
        return None;
    }
    Some((
        view::time(wall_time(&s.status, s.status.start_ms)?),
        view::time(wall_time(&s.status, s.end())?),
    ))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum QuickAction {
    Beginning,
    Record,
    Retry,
    Confirm,
}

impl QuickAction {
    pub(crate) fn caption(self) -> &'static str {
        match self {
            Self::Beginning => "From start",
            Self::Record => "Record now",
            Self::Retry => "Retry",
            Self::Confirm => "Confirm",
        }
    }

    pub(crate) fn description(self) -> &'static str {
        match self {
            Self::Beginning => "Watch from beginning",
            Self::Record => "Record now",
            Self::Retry => "Retry recording",
            Self::Confirm => "Confirm recording from now",
        }
    }
}

pub(crate) fn quick_action(state: &State) -> Option<QuickAction> {
    let s = current(state)?;
    if matches!(s.target, Tune::Recording { .. }) {
        return Some(QuickAction::Beginning);
    }
    let air = s.status.air.as_ref()?;
    if s.pending.is_some()
        || !air.can_record
        || live(state).read_only()
        || s.status.ended
        || air.own_recording != Some(false)
        || live(state).writing.is_some()
        || s.receipt().is_some()
    {
        return None;
    }
    Some(if s.confirming() {
        QuickAction::Confirm
    } else if retry_recording(state, air.channel, s.on_air()).is_some() {
        QuickAction::Retry
    } else {
        QuickAction::Record
    })
}

pub(crate) fn can_jump(state: &State) -> bool {
    current(state).is_some_and(|s| {
        !s.status.ended
            && (s.behind(state) > 6 || paused(state) || s.drag.is_some())
    })
}

pub(crate) fn label(state: &State) -> String {
    let Some(s) = current(state) else {
        return String::new();
    };
    if let Some(pending) = s.pending {
        return pending.caption(state);
    }
    if s.confirming() {
        let subject = s.on_air().map_or_else(
            || "live for one hour".to_owned(),
            |p| {
                format!(
                    "“{}” live until {}",
                    view::shorten(&view::airing(p), 48),
                    view::ending_label(p.start, p.end, p.end_inferred)
                )
            },
        );
        return format!("Record {subject}? Earlier video won’t be saved.");
    }
    if let Some(problem) = &s.status.problem {
        return problem.clone();
    }
    if s.status.ended {
        return match s.target {
            Tune::Recording { .. } => "Recording finished",
            Tune::Channel { .. } => "Buffered video",
        }
        .into();
    }
    if live(state).writing.is_some() {
        return "Scheduling recording…".into();
    }
    if let Some(receipt) = s.receipt() {
        return receipt.into();
    }
    if let Some(problem) = &live(state).error {
        return problem.clone();
    }
    if s.expired_pause(state) {
        return "Paused video expired. Play resumes at the oldest available point.".into();
    }
    let delay = s.behind(state);
    let growing = matches!(s.target, Tune::Recording { .. });
    let own = s
        .status
        .air
        .as_ref()
        .is_some_and(|a| a.own_recording == Some(true));
    let mut text = if delay <= 6 {
        if growing {
            "At recording edge".into()
        } else {
            "LIVE".to_owned()
        }
    } else {
        let playing = wall_time(&s.status, s.position(state))
            .filter(|_| !growing)
            .map(|t| format!("{}   ·   ", view::time(t)))
            .unwrap_or_default();
        format!("{playing}{}:{:02} behind live", delay / 60, delay % 60)
    };
    if own || growing {
        text.push_str("   ·   Recording now");
    }
    if live(state).tuning.is_some() {
        text.push_str("   ·   Tuning…");
    }
    text
}

// Mark only known guide boundaries inside the buffered media. A missing
// listing leaves a gap. Never infer a transition from the current clock.
pub(super) fn boundaries(status: &Reception) -> Vec<f32> {
    let (Some(first), Some(air)) = (status.first_ms, status.air.as_ref())
    else {
        return Vec::new();
    };
    let mut cuts: Vec<_> = air
        .listings
        .iter()
        .flat_map(|p| [p.start, p.end])
        .filter_map(|at| at.checked_mul(1000)?.checked_sub(first))
        .filter_map(|offset| u64::try_from(offset).ok())
        .filter(|offset| *offset > 0 && *offset < status.duration_ms)
        .collect();
    cuts.sort_unstable();
    cuts.dedup();
    cuts.into_iter()
        .map(|offset| offset as f32 / status.duration_ms as f32)
        .collect()
}

struct Boundaries(Vec<f32>);
impl<M> iced::widget::canvas::Program<M> for Boundaries {
    type State = ();
    fn draw(
        &self,
        _: &(),
        renderer: &iced::Renderer,
        _: &iced::Theme,
        bounds: iced::Rectangle,
        _: iced::mouse::Cursor,
    ) -> Vec<iced::widget::canvas::Geometry> {
        use iced::{Color, Point, Size, widget::canvas};
        let mut frame = canvas::Frame::new(renderer, bounds.size());
        let scale=bounds.height / ferrex_player_playback::constants::player_controls::SEEK_BAR_HIT_ZONE_HEIGHT;
        let mut last = 0.;
        for fraction in &self.0 {
            let x = (bounds.width * fraction).round();
            if x - last < 6. * scale || bounds.width - x < 6. * scale {
                continue;
            }
            last = x;
            frame.fill_rectangle(
                Point::new(x - scale, bounds.height / 2. - 5. * scale),
                Size::new(2. * scale, 10. * scale),
                Color::WHITE.scale_alpha(0.84),
            );
        }
        vec![frame.into_geometry()]
    }
}

pub(crate) fn seek_bar<M: Clone + 'static>(
    state: &State,
    scale: f32,
    change: impl Fn(f64) -> M + 'static,
    release: M,
) -> Element<'static, M> {
    use ferrex_player_playback::{
        constants::player_controls, controls::seek_style,
    };
    let (at, duration) = window_time(state).unwrap_or_default();
    let height = player_controls::SEEK_BAR_HIT_ZONE_HEIGHT * scale;
    let bar = slider(0.0..=duration.max(1.), at, change)
        .step(1.)
        .height(height)
        .width(Length::Fill)
        .style(seek_style(scale))
        .on_release(release);
    let cuts = current(state)
        .map(|s| boundaries(&s.status))
        .unwrap_or_default();
    if cuts.is_empty() {
        return bar.into();
    }
    let marks = iced::widget::canvas(Boundaries(cuts))
        .width(Length::Fill)
        .height(height);
    iced::widget::stack![bar, marks].into()
}

pub(crate) fn transport(
    state: &State,
    size: iced::Size,
) -> Option<Element<'static, DomainMessage>> {
    use ferrex_player_kit::{Ink, Kit, Type, action, label as line};
    use iced::widget::Space;
    let s = current(state)?;
    if !state.domains.player.state.controls {
        return None;
    }
    let scale = state.domains.ui.state.size_provider.scale;
    let kit = Kit::new(scale);
    let mut body = column![].spacing(6. * scale);
    if let Some((title, next)) = titles(state) {
        let mut info = row![
            line(&kit, title)
                .size(Type::Heading)
                .medium()
                .lines(2)
                .fill()
        ]
        .spacing(16. * scale)
        .align_y(iced::Alignment::Center);
        if size.width > 720. * scale
            && let Some(next) = next
        {
            info = info.push(
                line(&kit, next)
                    .lines(2)
                    .size(Type::Body)
                    .ink(Ink::Soft)
                    .fill()
                    .right(),
            );
        }
        body = body.push(info);
    }
    let warning = s.status.problem.is_some()
        || live(state).error.is_some()
        || s.expired_pause(state);
    let state_line = line(&kit, label(state))
        .size(Type::Body)
        .medium()
        .ink(if warning { Ink::Attention } else { Ink::Live })
        .lines(if s.confirming() { 3 } else { 2 });
    let mut buttons =
        row![].align_y(iced::Alignment::Center).spacing(8. * scale);
    if switching(state) && !s.confirming() {
        buttons = buttons
            .push(
                action(&kit, "CH −")
                    .named("Previous channel")
                    .on_press(dispatch(Action::Switch(-1))),
            )
            .push(
                action(&kit, "CH +")
                    .named("Next channel")
                    .on_press(dispatch(Action::Switch(1))),
            );
    }
    if s.confirming() {
        buttons = buttons
            .push(action(&kit, "Cancel").on_press(dispatch(Action::Disarm)))
            .push(
                action(&kit, "Confirm recording")
                    .lead()
                    .on_press(dispatch(Action::Quick)),
            );
    } else {
        if let Some(quick) = quick_action(state) {
            let caption = match quick {
                QuickAction::Beginning => "From beginning",
                _ => quick.description(),
            };
            buttons = buttons
                .push(action(&kit, caption).on_press(dispatch(Action::Quick)));
        }
        if can_jump(state) {
            buttons = buttons.push(
                action(&kit, "Jump to live")
                    .lead()
                    .on_press(dispatch(Action::Jump)),
            );
        }
    }
    if size.width > 820. * scale && !warning && !s.confirming() {
        body = body.push(
            row![state_line, Space::new().width(Length::Fill), buttons]
                .align_y(iced::Alignment::Center),
        );
    } else {
        body = body.push(state_line).push(buttons.wrap());
    }
    let start = s.status.start_ms;
    let seek = seek_bar(
        state,
        scale,
        move |at| {
            dispatch(Action::Move(start.saturating_add((at * 1000.) as u64)))
        },
        dispatch(Action::Release),
    );
    let (elapsed, total) = window_time(state)?;
    let stamp = crate::domains::player::view::format_time;
    let (from, to) =
        clocks(state).unwrap_or_else(|| (stamp(elapsed), stamp(total)));
    let rail = row![line(&kit, from), seek, line(&kit, to)]
        .align_y(iced::Alignment::Center)
        .spacing(10. * scale);
    let pad = if size.width < 480. * scale { 14. } else { 28. };
    Some(
        container(body.push(rail))
            .width(Length::Fill)
            .padding([0., pad * scale])
            .into(),
    )
}
