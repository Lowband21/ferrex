//! One picture at a time. Reserve space for the controls even while reading
//! the next still, so the button to stop a scan stays under the pointer.
use super::*;
use ferrex_core::api::types::story::StoryMarkKind;
use ferrex_player_kit::{tone, word};
use ferrex_player_playback::{theme, ui_support::icon_text_with_size};
use iced::{
    Alignment, Color, ContentFit, Element, Font,
    Length::{self, Fill},
    Size, font,
    widget::{
        Space, Stack, button, column, container, image, responsive, row, text,
    },
};
use lucide_icons::Icon;
const BOLD: Font = Font {
    weight: font::Weight::Semibold,
    ..Font::DEFAULT
};

pub(crate) fn view(state: &State) -> Option<Element<'_, DomainMessage>> {
    let picker = state.ordinary_playback.finder.as_ref()?;
    if !picker.current(state) {
        return None;
    }
    let couch = state.interface_mode.is_tenfoot();
    Some(responsive(move |size| picker.surface(size, couch)).into())
}

impl Picker {
    pub(super) fn actions(&self) -> Vec<Action> {
        use Action::*;
        if self.committing.is_some() {
            return Vec::new();
        }
        if self.welcome && self.failed.is_none() {
            return vec![Reveal, Close];
        }
        let Some(pic) = self.picture.as_ref() else {
            return if self.failed.is_some_and(|(_, err)| {
                !err.stale() && err != Fault::Unsupported
            }) {
                vec![Retry, Close]
            } else {
                vec![Close]
            };
        };
        if self.menu {
            return self
                .other_starts(pic.loc)
                .into_iter()
                .map(|(action, _)| action)
                .chain([More])
                .collect();
        }
        let mut actions = vec![];
        if self.failed.is_some() {
            if !matches!(
                self.failed,
                Some((_, Fault::Changed | Fault::Access | Fault::Unsupported))
            ) {
                actions.push(Retry)
            }
            if pic.earlier().is_some() {
                actions.push(Earlier)
            }
        } else if self.review {
            if pic.earlier().is_some() {
                actions.push(Earlier)
            }
            actions.extend([Explore, Play]);
        } else if self.scanning {
            actions.extend([Unknown, Scan]);
        } else {
            if pic.earlier().is_some() {
                actions.push(Earlier)
            }
            if self.next().is_some() {
                actions.push(Next)
            } else if self.later_episode() {
                actions.push(NextEpisode)
            }
            actions.push(if pic.loc.episodes { Episode } else { Play });
            if self.next().is_some() {
                actions.push(Scan)
            }
        }
        if !self.other_starts(pic.loc).is_empty() {
            actions.push(More)
        }
        actions.push(Close);
        actions
    }
    pub(super) fn selection(&self) -> Action {
        let choices = self.actions();
        if let Some(a) = self.focus.filter(|a| choices.contains(a)) {
            return a;
        }
        if self.menu {
            return choices.first().copied().unwrap_or(Action::More);
        }
        if self.failed.is_some() {
            return choices.first().copied().unwrap_or(Action::Close);
        }
        if self.scanning {
            return Action::Unknown;
        }
        if self.review {
            return Action::Play;
        }
        // Keep the forward action selected at an episode boundary.
        // A new press is still required to enter the next episode.
        for action in [Action::Next, Action::NextEpisode, Action::Episode] {
            if choices.contains(&action) {
                return action;
            }
        }
        choices.first().copied().unwrap_or(Action::Close)
    }
    fn ready_for(&self, action: Action) -> bool {
        use Action::*;
        !self.waiting()
            || matches!(action, Reveal | Unknown | Earlier | More | Close)
            || (action == Scan && self.scanning)
    }

    pub(super) fn move_focus(&mut self, reverse: bool) {
        let mut choices = self.actions();
        if reverse {
            choices.reverse();
        }
        let selected = self.selection();
        if let Some(index) = choices.iter().position(|a| *a == selected) {
            self.focus = choices
                .iter()
                .cycle()
                .skip(index + 1)
                .take(choices.len())
                .copied()
                .find(|a| self.ready_for(*a));
        }
    }

    pub(super) fn label(&self, a: Action, short: bool) -> &'static str {
        use Action::*;
        let episodes = self.picture.as_ref().is_some_and(|p| p.loc.episodes);
        match a {
            Reveal => "Show previews",
            Scan if self.scanning && self.next().is_none() => "Keep picture",
            Scan if self.scanning => "Pause scan",
            Scan if short => "Scan",
            Scan => "Scan ahead",
            Next if short => "Next",
            Next if episodes => "Next episode",
            Next => "Next moment",
            Earlier => "Earlier",
            Play if short => "Play here",
            Play => "Play from here",
            Unknown => "This is new",
            Explore => "Keep looking",
            Episode => "Look inside",
            More if self.menu => "Back",
            More if short => "More",
            More => "Start elsewhere",
            First if short => "First episode",
            First => "From first episode",
            Beginning if self.catalog.entries.len() > 1 => "Episode start",
            Beginning => "From beginning",
            NextEpisode if short => "Next ep.",
            NextEpisode => "Next episode",
            PreviousSeason if short => "Prev. season",
            PreviousSeason => "Previous season",
            NextSeason => "Next season",
            PreviousEpisode if short => "Prev. ep.",
            PreviousEpisode => "Previous episode",
            Close if self.committing.is_some() => "Starting…",
            Close => "Close",
            Retry if matches!(self.failed, Some((_, Fault::Play))) => {
                "Retry playback"
            }
            Retry => "Try again",
            _ => "",
        }
    }

    fn button(&self, a: Action, layout: Layout) -> Element<'_, DomainMessage> {
        use Action::*;
        let s = layout.scale;
        let label = self.label(a, layout.short);
        let chosen = a == self.selection();
        let plain = matches!(a, More | Close | Scan);
        let enabled = self.actions().contains(&a) && self.ready_for(a);
        let sign = match a {
            Play => Some(Icon::Play),
            Scan if self.scanning && self.next().is_none() => Some(Icon::Check),
            Scan if self.scanning => Some(Icon::Pause),
            Scan => Some(Icon::FastForward),
            Earlier | PreviousEpisode | PreviousSeason => {
                Some(Icon::ChevronLeft)
            }
            Reveal | Next | NextEpisode | NextSeason => {
                Some(Icon::ChevronRight)
            }
            Close => Some(Icon::X),
            Retry => Some(Icon::RotateCcw),
            More if !self.menu => Some(Icon::Ellipsis),
            _ => None,
        }
        .filter(|_| !layout.short || a == Close);
        let mut line = row![].spacing(7. * s).align_y(Alignment::Center);
        let leading = sign.is_some()
            && !matches!(a, Reveal | Next | NextEpisode | NextSeason);
        if let Some(icon) = sign.filter(|_| leading) {
            line = line.push(icon_text_with_size(icon, s * 17.))
        }
        line = line.push(text(label).font(BOLD).size(s * 16.));
        if let Some(icon) = sign.filter(|_| !leading) {
            line = line.push(icon_text_with_size(icon, s * 17.))
        }
        let mut item = button(line)
            .padding([
                if a == Scan { 5. * s } else { 11. * s },
                if layout.short { 10. * s } else { 16. * s },
            ])
            .style(move |_, status| {
                let hover = matches!(
                    status,
                    button::Status::Hovered | button::Status::Pressed
                );
                let (background, text_color) = if !enabled {
                    (tone::raised(), theme::off())
                } else if chosen {
                    (
                        if hover { word::text() } else { theme::accent() },
                        tone::canvas(),
                    )
                } else if hover {
                    (word::text(), tone::canvas())
                } else if a == Scan {
                    (Color::TRANSPARENT, theme::accent())
                } else if plain {
                    (Color::TRANSPARENT, word::soft())
                } else {
                    (tone::raised(), word::text())
                };
                button::Style {
                    background: Some(background.into()),
                    text_color,
                    ..Default::default()
                }
            });
        if enabled {
            item = item.on_press(event(Kind::Press(self.id, a)))
        }
        item.into()
    }

    fn guidance(&self, couch: bool, short: bool) -> &'static str {
        if self.committing.is_some() {
            return "Checking this starting point…";
        }
        if self.menu {
            return if self.offer.origin.limit.is_some() {
                "Choose where to look. Your saved position stays put."
            } else {
                "Choose where to look. Playback stays stopped."
            };
        }
        if let Some((_, err)) = self.failed {
            return err.copy();
        }
        let Some(p) = &self.picture else {
            return "Getting the first picture…";
        };
        if self.waiting() {
            return "Loading picture…";
        }
        if self.held.is_some() {
            return "Let go when it looks unfamiliar.";
        }
        if self.review {
            if p.loc.index == 0 {
                return "You’re at the beginning. Play when you’re ready.";
            }
            return "One moment back. Go earlier if you’re unsure.";
        }
        if self.scanning {
            if self.next().is_none() {
                return "Last picture. Keep it if it’s familiar, or choose “This is new” to go back.";
            }
            return if p.loc.episodes {
                "Choose “This is new” to look inside the previous episode."
            } else {
                "Choose “This is new” to review the previous moment."
            };
        }
        if self.next().is_none() {
            if self.later_episode() {
                return if short {
                    "End of episode. Choose Next ep. to continue."
                } else {
                    "Last picture in this episode. Choose Next episode to continue."
                };
            }
            if p.loc.episodes {
                return "Last available episode. Look inside to find a moment.";
            }
            if p.earlier().is_none() {
                return "Only the opening is available. Play here or close to go back.";
            }
            if self.entry().is_some_and(|e| e.limit.is_some()) {
                return "Last picture before Resume. Play here or go earlier.";
            }
            return "Last picture. Choose an earlier moment or play here.";
        }
        if p.loc.episodes {
            return "Find the last episode you remember, then look inside it.";
        }
        if !p.near_input
            && self.offer.origin.limit.is_some()
            && p.loc == Location::start(self.catalog.first)
            && self.later_episode()
        {
            return if short {
                "One episode before Resume in case autoplay continued."
            } else {
                "We started one episode before Resume in case autoplay kept going."
            };
        }
        if short {
            return "Step through the pictures or scan ahead.";
        }
        if couch {
            return "Step with Left and Right, or choose Scan ahead to advance automatically.";
        }
        "Hold → while it looks familiar. Release at the first picture you don’t remember."
    }

    fn introduction(
        &self,
        layout: Layout,
        couch: bool,
    ) -> Element<'_, DomainMessage> {
        let s = layout.scale;
        let title = if self.catalog.tour {
            "Which episode looks familiar?"
        } else {
            "Where did you leave off?"
        };
        let purpose = if self.catalog.tour {
            "Browse one silent picture per episode, then look inside the last one you remember."
        } else {
            "Look through silent pictures to find the last moment you remember."
        };
        let how = if couch {
            "Choose Scan ahead to advance automatically. Select “This is new” at the first unfamiliar picture to go back one."
        } else {
            "Use the arrows to step or drag to jump. Hold → to scan. Release at the first unfamiliar picture to go back one."
        };
        let mut content = column![
            text(title).size(if layout.short { 23. * s } else { 30. * s }).font(BOLD).color(word::text()),
            text(purpose).size(18. * s).color(word::text()),
            text(how).size(16. * s).color(word::soft()),
            text("Previews can show something new. Your saved place stays the same until you choose Play.")
                .size(16. * s).color(word::soft()),
        ].spacing(if layout.short { 9. * s } else { 16. * s });
        if let Some((_, fault)) = self.failed {
            content = content
                .push(text(fault.copy()).size(16. * s).color(theme::deletes()));
        }
        if let Some(action) =
            self.actions().into_iter().find(|a| *a != Action::Close)
        {
            content = content.push(self.button(action, layout));
        }
        container(
            container(content)
                .max_width(540. * s)
                .padding([6. * s, 14. * s]),
        )
        .center(Fill)
        .into()
    }

    pub(super) fn surface(
        &self,
        bounds: Size,
        couch: bool,
    ) -> Element<'_, DomainMessage> {
        let layout = Layout::new(bounds, couch);
        let Layout {
            scale: s,
            short,
            narrow,
        } = layout;
        let gap = if short { 6. * s } else { 10. * s };
        let pad = if short { 12. * s } else { 26. * s };
        let mut header = row![
            icon_text_with_size(Icon::Film, s * 21.).color(theme::accent()),
            text("Find my place")
                .font(BOLD)
                .size(s * 21.)
                .color(word::text()),
            Space::new().width(Fill)
        ]
        .spacing(10. * s)
        .align_y(Alignment::Center);
        if !short && let Some(end) = self.offer.origin.limit {
            header = header.push(
                text(format!("Resume  ·  {}", self.offer.origin.at(end)))
                    .size(15. * s)
                    .color(word::soft()),
            )
        }
        if self.actions().contains(&Action::More) && !self.menu {
            header = header.push(self.button(Action::More, layout));
        }
        if !self.menu {
            header = header.push(self.button(Action::Close, layout))
        }
        let header = container(header).width(Fill).padding([6. * s, pad]);

        if self.welcome {
            return container(column![
                header,
                self.introduction(layout, couch)
            ])
            .width(Fill)
            .height(Fill)
            .style(|_| tone::canvas().into())
            .into();
        }

        let mut screen = Stack::new().width(Fill).height(Fill);
        if let Some(pic) = &self.picture {
            screen = screen.push(
                image(pic.handle.clone())
                    .width(Fill)
                    .height(Fill)
                    .content_fit(ContentFit::Contain),
            );
        }
        if self.picture.is_none()
            || self.committing.is_some()
            || (self.failed.is_some() && !self.menu)
        {
            let words = if self.committing.is_some() {
                "Starting playback…"
            } else if matches!(self.failed, Some((_, Fault::Play))) {
                "Playback hasn’t started"
            } else if self.failed.is_some() {
                "Picture unavailable"
            } else {
                "Finding your place…"
            };
            screen = screen.push(
                container(
                    text(words).size(22. * s).font(BOLD).color(word::text()),
                )
                .center(Fill)
                .style(|_| tone::well().scale_alpha(0.78).into()),
            );
        }
        let stage = container(screen)
            .width(Fill)
            .height(Fill)
            .style(|_| Color::BLACK.into());

        let mut details = row![].align_y(Alignment::Center).spacing(12. * s);
        let mut fraction = 0.;
        let mut timeline = None;
        let mut jump = None;
        if let (Some(pic), Some(e)) = (self.picture.as_ref(), self.entry()) {
            let position = pic.point().position_ms;
            let label = if pic.loc.episodes {
                e.number().unwrap_or_default()
            } else {
                e.at(position)
            };
            details = details
                .push(text(label).size(21. * s).font(BOLD).color(word::text()));
            if !short {
                let source = if pic.near_input {
                    "Near your last control change"
                } else if pic.loc.episodes {
                    "By episode"
                } else if self.review && self.available() && !self.menu {
                    "Ready to play"
                } else if pic.loc.index == 0 {
                    "Beginning"
                } else {
                    match pic.map.marks[pic.loc.index].kind {
                        StoryMarkKind::Chapter => "Chapter",
                        StoryMarkKind::Dialogue => "Dialogue break",
                        StoryMarkKind::Interval => "Time interval",
                    }
                };
                details = details
                    .push(text(source).size(15. * s).color(theme::accent()))
            }
            let (i, n) = if pic.loc.episodes {
                (pic.loc.episode, self.catalog.entries.len())
            } else {
                (pic.loc.index, pic.map.marks.len())
            };
            if !couch && n > 1 && self.jump(i).is_some() {
                let selected = self.scrub.unwrap_or(pic.loc);
                let index = if selected.episodes {
                    selected.episode
                } else {
                    selected.index
                };
                timeline = Some((index, n));
                if self.scrub.is_some() {
                    let dest = if selected.episodes {
                        self.catalog.entries[index].number().unwrap_or_default()
                    } else {
                        e.at(pic.map.marks[index].start_ms)
                    };
                    jump = Some(format!("Jump to {dest}"));
                }
            }
            // The progress bar and the draggable track use the same
            // scale. Pausing at a long chapter must not move the thumb.
            fraction = i as f32 / n.saturating_sub(1).max(1) as f32;
            details = details.push(Space::new().width(Fill).height(33. * s));
            if !narrow {
                let count = if pic.loc.episodes {
                    "Episode"
                } else {
                    "Picture"
                };
                details = details.push(
                    text(format!("{count} {} of {n}", i + 1))
                        .color(word::soft())
                        .size(15. * s),
                )
            }
            if self.actions().contains(&Action::Scan) {
                details = details.push(self.button(Action::Scan, layout));
            }
        }
        let marker = (fraction * 1000.).round().clamp(1., 999.) as u16;
        let rail = row![
            container(Space::new().height(3. * s))
                .width(Length::FillPortion(marker))
                .style(|_| theme::accent().into()),
            container(Space::new().height(3. * s))
                .width(Length::FillPortion(1000 - marker))
                .style(|_| tone::raised().into())
        ]
        .width(Fill);
        // The slider indexes actual available previews. Only release
        // requests a new image. A drag never writes a playback position.
        let rail: Element<'_, DomainMessage> = match timeline {
            Some((i, n)) => {
                let id = self.id;
                container(
                    iced::widget::slider(
                        0..=(n - 1) as u32,
                        i as u32,
                        move |value| {
                            event(Kind::Press(
                                id,
                                Action::Scrub(value as usize),
                            ))
                        },
                    )
                    .style(crate::domains::ui::theme::Slider::style())
                    .on_release(event(Kind::Press(id, Action::Seek)))
                    .height(18. * s),
                )
                .padding([0., pad])
                .width(Fill)
                .into()
            }
            None => container(rail)
                .padding([0., if couch { 0. } else { pad }])
                .height(if couch { 3. * s } else { 18. * s })
                .align_y(Alignment::Center)
                .width(Fill)
                .into(),
        };
        let note = text(
            jump.unwrap_or_else(|| self.guidance(couch, short).to_owned()),
        )
        .size(17. * s)
        .color(if self.failed.is_some() && !self.menu {
            theme::deletes()
        } else {
            word::soft()
        });
        // Stepping, stopping a scan and returning to browse share the
        // centre. Playback always requires a separate click on the right.
        let mut left = row![].spacing(gap).align_y(Alignment::Center);
        let mut right = row![].spacing(gap).align_y(Alignment::Center);
        let mut middle = None;
        let mut buttons = 0;
        let mut actions = self.actions();
        if !self.menu
            && !self.scanning
            && !self.review
            && self.picture.is_some()
            && self.failed.is_none()
            && self.committing.is_none()
        {
            // Keep the unavailable direction visible, so a second click
            // on Next at the end cannot land on Play or Look inside.
            if !actions.contains(&Action::Earlier) {
                actions.insert(0, Action::Earlier);
            }
            if !actions.contains(&Action::Next)
                && !actions.contains(&Action::NextEpisode)
            {
                actions.insert(1, Action::Next);
            }
        }
        for a in actions {
            if matches!(a, Action::Close | Action::Scan)
                || (a == Action::More && !self.menu)
            {
                continue;
            }
            if !self.menu
                && matches!(
                    a,
                    Action::Next
                        | Action::NextEpisode
                        | Action::Unknown
                        | Action::Explore
                )
            {
                middle = Some(self.button(a, layout));
            } else if middle.is_some() || (narrow && buttons >= 3) {
                right = right.push(self.button(a, layout))
            } else {
                left = left.push(self.button(a, layout))
            }
            buttons += 1;
        }
        let line: Element<'_, DomainMessage> = if let Some(mid) = middle {
            row![
                container(left).width(Fill).align_x(Alignment::End),
                mid,
                container(right).width(Fill).align_x(Alignment::Start)
            ]
            .width(Fill)
            .align_y(Alignment::Center)
            .spacing(gap)
            .into()
        } else {
            container(
                column![left, right]
                    .spacing(if narrow && buttons > 3 { gap } else { 0. })
                    .align_x(Alignment::Center),
            )
            .center_x(Fill)
            .into()
        };
        let mut deck = column![details, note, line].spacing(gap);
        if !short && (couch || bounds.height > 620. * s) {
            let choosing = self.next().is_none()
                || self.review
                || self.failed.is_some()
                || self.committing.is_some();
            let keys = if self.menu && couch {
                "Left / Right   Choose      ·      OK   Select      ·      Back   Return"
            } else if self.menu {
                "←  →   Choose      ·      Enter   Select      ·      Esc   Back"
            } else if choosing && couch {
                "Up / Down   Choose      ·      OK   Select      ·      Back   Cancel"
            } else if choosing {
                "Tab   Choose      ·      Enter   Select      ·      Esc   Cancel"
            } else if couch {
                "Left / Right   Step      ·      Up / Down   Choose      ·      OK   Select      ·      Back   Cancel"
            } else {
                "←  →   Step      ·      Space   Scan / pause      ·      Tab   Choose      ·      Enter   Select      ·      Esc   Cancel"
            };
            deck = deck.push(
                container(text(keys).size(13. * s).color(theme::off()))
                    .center_x(Fill),
            )
        }
        let deck = container(deck).padding([gap * 1.35, pad]).width(Fill);
        container(column![header, stage, rail, deck])
            .width(Fill)
            .height(Fill)
            .style(|_| tone::canvas().into())
            .into()
    }
}

#[derive(Clone, Copy)]
pub(super) struct Layout {
    scale: f32,
    pub(super) short: bool,
    narrow: bool,
}
impl Layout {
    pub(super) fn new(bounds: Size, couch: bool) -> Self {
        let scale = (bounds.height / if couch { 560. } else { 740. })
            .min(bounds.width / if couch { 865. } else { 990. })
            .clamp(0.82, if couch { 2.1 } else { 1.5 });
        Self {
            scale,
            short: bounds.width < 930. * scale || bounds.height < 536. * scale,
            narrow: bounds.width < 535. * scale,
        }
    }
}
