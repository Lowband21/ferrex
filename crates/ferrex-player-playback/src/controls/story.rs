//! The desktop player and the couch share one set of read-only shortcuts.
//! Nothing here takes keyboard focus, opens a menu or creates a replay until
//! a viewer chooses an action.
use super::{hinted, story_choice, with_remote};
use crate::{
    messages::PlayerMessage,
    state::PlayerDomainState,
    story::{Action as StoryAction, Controls, OnPause},
    theme,
    ui_support::icon_text,
};
use ferrex_core::api::types::story::StoryQuote;
use iced::{
    Alignment, Color, Element, Length, Padding, Size,
    widget::{
        Space, Stack, button, column, container, opaque, row, scrollable, text,
        tooltip,
    },
};
use lucide_icons::Icon;

/// What a list leaves free at its right: the 10 of the block that scrolls it,
/// and a gap in front of that.
const SCROLLER: f32 = 13.0;

fn hint<'a>(
    item: Element<'a, PlayerMessage>,
    reason: Option<&'static str>,
    position: tooltip::Position,
    scale: f32,
) -> Element<'a, PlayerMessage> {
    match reason {
        Some(reason) => hinted(item, reason, position, scale),
        None => item,
    }
}

fn header<'a>(
    controls: &'a Controls,
    title: &'a str,
    scale: f32,
    pinned: bool,
) -> Element<'a, PlayerMessage> {
    let title = controls.movie_question().map_or_else(|| text(title), text);
    let mut line = row![title.size(24.0 * scale)].align_y(Alignment::Center);
    if pinned {
        let close = if controls.busy {
            "Cancel"
        } else if !controls.threads.is_empty() {
            "Back"
        } else {
            "Close"
        };
        line = line.push(Space::new().width(Length::Fill)).push(
            button(text(close).size(15.0 * scale))
                .style(theme::button_ghost)
                .padding([5.0 * scale, 9.0 * scale])
                .on_press(PlayerMessage::Story(StoryAction::Back)),
        );
    }
    let status = controls.status.unwrap_or_else(|| controls.description());
    let news = controls.status.is_some()
        || controls.busy
        || controls.pause.report_failed
        || controls.pause.needs_retry();
    let words = text(status).size(16.0 * scale).color(if news {
        Color::WHITE
    } else {
        theme::quiet()
    });
    let mut notice = container(words)
        .width(Length::Fill)
        .padding([7.0 * scale, 12.0 * scale])
        .style(if news {
            theme::container_news
        } else {
            theme::container_subtle
        });
    if pinned {
        notice = notice.center_y(76.0 * scale);
    }
    // News has a line in front of it, so that a glance finds it.
    let mark = news.then(|| {
        let mark = Space::new().width(3.0 * scale).height(Length::Fill);
        container(mark).style(|_| theme::accent().into())
    });
    column![line, Stack::new().push(notice).push(mark)]
        .spacing(8.0 * scale)
        .into()
}

fn exchange_panel(
    story: &Controls,
    size: Size,
    scale: f32,
) -> Element<'_, PlayerMessage> {
    let head = row![
        icon_text(Icon::RotateCcw)
            .size(19. * scale)
            .color(theme::accent()),
        text("Replay exchange")
            .size(19. * scale)
            .font(super::STRONG),
        Space::new().width(Length::Fill),
        text("CC")
            .size(14. * scale)
            .color(theme::accent())
            .font(super::STRONG),
    ]
    .align_y(Alignment::Center)
    .spacing(10. * scale);
    let mut body = column![
        head,
        text(story.status.unwrap_or("Preparing the replay…")).size(16. * scale)
    ]
    .spacing(12. * scale);
    if story.busy {
        body = body.push(
            text("Captions are on just for this replay.")
                .size(14. * scale)
                .color(theme::quiet()),
        );
    }
    let mut options = row![].align_y(Alignment::Center).spacing(6. * scale);
    for (action, title) in story.choices() {
        let primary = action == StoryAction::RewindTen;
        options = options.push(
            button(text(title).size(14. * scale))
                .padding([9. * scale, 11. * scale])
                .style(if primary {
                    theme::button_play
                } else {
                    theme::button_ghost
                })
                .on_press(PlayerMessage::Story(action)),
        );
    }
    let panel = container(body.push(options.wrap()))
        .padding(18. * scale)
        .width((414. * scale).min(size.width - 12.).max(1.));
    container(scrollable(panel).style(theme::scrollable_dark))
        .max_height((size.height - 16.).max(1.))
        .into()
}

impl PlayerDomainState {
    pub(crate) fn story_panel(
        &self,
        size: Size,
        scale: f32,
    ) -> Element<'_, PlayerMessage> {
        let story = &self.story;
        if story.exchange {
            return exchange_panel(story, size, scale);
        }
        let title = story.edits.selection().map_or_else(
            || {
                if story.edits.open {
                    "My story edits"
                } else if story.pause.confirm_earlier {
                    "Earlier episodes"
                } else {
                    "Story"
                }
            },
            |saved| saved.name.as_str(),
        );
        let pinned = (story.main_panel() || !story.threads.is_empty())
            && size.height >= 245.0 * scale
            && size.width >= 406.0 * scale;
        let mut body = iced::widget::Column::new().spacing(7.0 * scale);
        if !pinned {
            body = body.push(header(story, title, scale, false));
        }
        if !story.busy
            && story.edits.open
            && story.edits.cuts.is_none()
            && (story.edits.composing || story.edits.review.is_some())
        {
            body = body.push(
                iced::widget::text_input("Edit name", &story.edits.name)
                    .on_input(|name| {
                        PlayerMessage::Story(StoryAction::Edit(
                            crate::story::EditAction::Name(name),
                        ))
                    })
                    .size(16.0 * scale)
                    .padding(10.0 * scale)
                    .style(theme::text_input_dark),
            );
        }
        if let Some(pair) =
            story.edits.adjustments.get(story.edits.review_index)
        {
            body = body.push(text(pair.as_str()).size(14.0 * scale));
        }
        let callback = story.disabled_reason(&StoryAction::Callback).is_none();
        let recent = story
            .pause
            .context
            .as_ref()
            .is_some_and(|p| p.recent_ms != 0);
        // Explain unavailable choices beside the menu, so reading a
        // hover hint never covers the pinned result on a wide screen.
        let tip = || {
            if size.width >= 766. * scale {
                tooltip::Position::Left
            } else {
                tooltip::Position::Bottom
            }
        };
        for (action, label) in story.choices() {
            if pinned && action == StoryAction::Back {
                // The fixed Close, Back or Cancel stays reachable even
                // when the remaining rows must scroll.
                continue;
            }
            if action == StoryAction::Thread {
                let why =
                    story.disabled_reason(&StoryAction::Query(String::new()));
                let mut query = iced::widget::text_input(
                    "Name or phrase (optional)",
                    &story.query,
                )
                .size(16.0 * scale)
                .padding(10.0 * scale)
                .style(theme::text_input_dark);
                if why.is_none() {
                    query = query.on_input(|s| {
                        PlayerMessage::Story(StoryAction::Query(s))
                    });
                    if story.disabled_reason(&action).is_none() {
                        query = query.on_submit(PlayerMessage::Story(
                            StoryAction::Thread,
                        ));
                    }
                }
                body = body.push(hint(query.into(), why, tip(), scale));
            }
            let reason = story.disabled_reason(&action);
            let primary = match action {
                StoryAction::Callback | StoryAction::Enable => true,
                StoryAction::Recent => !callback,
                StoryAction::Recap => !callback && !recent,
                StoryAction::Movie | StoryAction::Earlier => {
                    !callback
                        && !recent
                        && story.disabled_reason(&StoryAction::Recap).is_some()
                }
                _ => false,
            };
            let quiet = matches!(
                action,
                StoryAction::Back
                    | StoryAction::TogglePause
                    | StoryAction::Disable
            ) && !story.confirm_erase
                && !story.pause.confirm_earlier
                && story.pause.confirm_movie.is_none();
            let leads = primary && reason.is_none();
            let item = button(story_choice(
                &action,
                story.label(&action, label),
                16.0 * scale,
                false,
                leads,
            ))
            .style(move |theme, status| {
                if leads {
                    theme::button_play(theme, status)
                } else if quiet {
                    theme::button_ghost(theme, status)
                } else {
                    theme::button_raised(theme, status)
                }
            })
            .padding([10.0 * scale, 12.0 * scale])
            .width(Length::Fill)
            .on_press_maybe(
                reason.is_none().then_some(PlayerMessage::Story(action)),
            );
            body = body.push(hint(item.into(), reason, tip(), scale));
        }
        // Keep the main menu at a stable height while a check or a
        // replay starts. Reserve room for a version-specific shortcut.
        let max_height = if !story.threads.is_empty() {
            178.0 + 52.0 * story.threads.len() as f32
        } else if pinned {
            if story.pause.supported { 644.0 } else { 548.0 }
        } else {
            688.0
        };
        let height =
            (size.height - 32.0 * scale).clamp(1.0, max_height * scale);
        let beside = Padding::ZERO.right(SCROLLER * scale);
        let rows =
            scrollable(body.padding(beside)).style(theme::scrollable_dark);
        let contents: Element<'_, PlayerMessage> = if pinned {
            column![
                container(header(story, title, scale, true)).padding(beside),
                rows.height(Length::Fill)
            ]
            .spacing(12.0 * scale)
            .into()
        } else {
            rows.into()
        };
        let edge = 17.0 * scale;
        let panel = container(contents)
            .width(Length::Fixed(422.0 * scale))
            .padding(Padding::new(edge).right(edge - SCROLLER * scale));
        if pinned {
            panel.height(height).into()
        } else {
            panel.max_height(height).into()
        }
    }
}

/// Only use server-validated text. Keep long runs, including strings
/// without spaces, from displacing the call to action or the transport.
fn shorten(value: &str, max: usize) -> String {
    let mut text = value.chars();
    let first = text.by_ref().take(max).collect::<String>();
    if text.next().is_none() {
        first
    } else {
        format!("{}…", first.trim_end())
    }
}

fn origin(quote: &StoryQuote) -> Option<String> {
    let at = crate::view::format_time(quote.source_ms as f64 / 1_000.);
    let (season, episode) = quote.season.zip(quote.episode)?;
    Some(format!("Earlier in S{season} E{episode}  ·  {at}"))
}

struct Card {
    heading: String,
    message: String,
    action: OnPause,
    label: String,
    secondary: Option<(OnPause, String)>,
}

fn suggestion(story: &Controls) -> Option<Card> {
    use OnPause::*;
    if !story.enabled {
        return Some(Card {
            heading: "Story".into(),
            message: "Replay a line or catch up without losing your place."
                .into(),
            action: Open,
            label: "Try Story".into(),
            secondary: None,
        });
    }
    let pause = &story.pause;
    let context = pause.context.as_deref()?;
    let action = pause.shortcut(story.can_manage)?;
    let card = match action {
        Callback if context.authored => Card {
            heading: "Story".into(),
            message: "A saved link starts here.".into(),
            action,
            label: "Replay linked scene".into(),
            secondary: Some((Open, "Open Story".into())),
        },
        Callback => {
            let quote = context.earlier.as_ref()?;
            let phrase = pause.follow_phrase()?;
            // A quotation or even one highlighted word could give away
            // a connection. Leave the choice to read or watch to the viewer.
            if !pause.line_revealed {
                return Some(Card {
                    heading: origin(quote)?,
                    message: String::new(),
                    action,
                    label: "Replay earlier line".into(),
                    secondary: Some((ReadLine, "Read line".into())),
                });
            }
            Card {
                heading: origin(quote)?,
                message: format!("“{}”", shorten(&quote.text, 95)),
                action,
                label: "Replay earlier line".into(),
                secondary: Some((
                    Follow,
                    format!("Follow “{}”", shorten(phrase, 16)),
                )),
            }
        }
        Earlier => Card {
            heading: "Catch me up".into(),
            message: "Choose what to include for this visit.".into(),
            action,
            label: "Recap earlier episodes…".into(),
            secondary: None,
        },
        Movie => Card {
            heading: "Catch me up".into(),
            message: "Already seen the opening?".into(),
            action,
            label: "Movie reminder…".into(),
            secondary: None,
        },
        _ => return None,
    };
    Some(card)
}

impl Card {
    fn secondary(&self, size: Size, scale: f32) -> Option<OnPause> {
        if size.height < 496. * scale || size.width < 460. * scale {
            return None;
        }
        self.secondary.as_ref().map(|(action, _)| *action)
    }
}

impl PlayerDomainState {
    fn pause_suggestion(
        &self,
        size: Size,
        s: f32,
    ) -> Option<(uuid::Uuid, Card)> {
        let pause = &self.story.pause;
        if !pause.visible(self.controls)
            || self.menu_is_open()
            || self.story.replay.is_some()
            || self.story.shared
            || !self.story.available
            || self.dragging
            || self.seeking
            || self.pending_eof.is_some()
            || !self.playback_snapshot().is_some_and(|s| s.is_paused())
        {
            return None;
        }
        let token = pause.token?;
        if size.height < 260. * s || size.width < 320. * s {
            return None;
        }
        Some((token, suggestion(&self.story)?))
    }

    /// Remote focus uses the exact actions shown for this pause. It never
    /// keeps the underlying dialogue in an input subscription.
    pub fn couch_pause_actions(
        &self,
        size: Size,
        scale: f32,
    ) -> [Option<StoryAction>; 2] {
        let s = scale * 1.28;
        let Some((token, card)) = self.pause_suggestion(size, s) else {
            return [None, None];
        };
        [
            Some(StoryAction::OnPause(token, card.action)),
            card.secondary(size, s)
                .map(|action| StoryAction::OnPause(token, action)),
        ]
    }

    /// A small, non-modal layer below the title and outside the subtitle band.
    pub fn pause_card(
        &self,
        size: Size,
        scale: f32,
        couch: bool,
        focus: Option<usize>,
    ) -> Option<Element<'_, PlayerMessage>> {
        let s = scale * if couch { 1.28 } else { 1. };
        let (token, card) = self.pause_suggestion(size, s)?;
        let secondary = card.secondary(size, s);
        // A scaled desktop can have three rows of controls below
        // the timeline. Leave those, the title and any film note clear.
        let note = if !couch && self.controls && self.film_note().is_some() {
            super::NOTE_HEIGHT * s
        } else {
            0.
        };
        let room = size.height - note;
        if !couch
            && self.controls
            && (self.open_quality_scale().is_some()
                || room < 288. * s
                || (size.width < 446. * s && room < 380. * s))
        {
            return None;
        }
        let narrow = room < 370. * s || size.width < 355. * s;
        let brief = room < 496. * s || size.width < 460. * s;
        let message = move |action| {
            PlayerMessage::Story(StoryAction::OnPause(token, action))
        };
        let hide = hint(
            button(icon_text(Icon::EyeOff).size(15. * s))
                .style(theme::button_ghost)
                .on_press(message(OnPause::Hide))
                .padding(5. * s)
                .into(),
            Some(
                "Hide Story on pause on this device. You can turn it back on from Story.",
            ),
            tooltip::Position::Top,
            s,
        );
        let dismiss = hint(
            button(icon_text(Icon::X).size(15. * s))
                .style(theme::button_ghost)
                .on_press(message(OnPause::Dismiss))
                .padding(5. * s)
                .into(),
            Some("Dismiss this suggestion"),
            tooltip::Position::Top,
            s,
        );
        // Play leads on this screen, so not even the first of these two
        // takes its color.
        let primary = button(text(card.label).size(15. * s))
            .style(move |theme, status| {
                let style = theme::button_raised(theme, status);
                with_remote(style, focus == Some(0), s)
            })
            .padding([if narrow { 5. } else { 7. } * s, 10. * s])
            .on_press(message(card.action));
        if narrow {
            // Leave all transport rows reachable in a short scaled window.
            let mut strip =
                row![primary].spacing(6. * s).align_y(Alignment::Center);
            if !couch {
                strip = strip.push(dismiss);
            }
            let strip = container(strip)
                .padding([2. * s, 4. * s])
                .style(theme::container_settings_panel);
            return Some(
                container(opaque(strip))
                    .padding(
                        iced::Padding::ZERO
                            .left(16. * s)
                            .top(note + (if couch { 70. } else { 56. }) * s),
                    )
                    .into(),
            );
        }
        let mut actions =
            row![primary].align_y(Alignment::Center).spacing(6. * s);
        if let (Some(action), Some((_, label))) = (secondary, card.secondary) {
            actions = actions.push(
                button(text(label).size(14. * s))
                    .style(move |theme, status| {
                        let style = theme::button_ghost(theme, status);
                        with_remote(style, focus == Some(1), s)
                    })
                    .padding([6. * s, 8. * s])
                    .on_press(message(action)),
            );
        }
        let mut title =
            row![text(card.heading).size(14. * s).color(theme::quiet())]
                .align_y(Alignment::Center);
        if !couch {
            title = title
                .push(Space::new().width(Length::Fill))
                .push(hide)
                .push(dismiss);
        }
        let mut body = column![title].spacing(8.0 * s);
        if !brief && !card.message.is_empty() {
            body = body.push(
                text(card.message)
                    .size(18.0 * s)
                    .color(Color::WHITE)
                    .wrapping(iced::widget::text::Wrapping::WordOrGlyph),
            );
        }
        let content = container(body.push(actions))
            .width(398. * s)
            .padding([10. * s, 15. * s])
            .style(theme::container_settings_panel);
        // A click on the quote, title or padding belongs to the card.
        // Leave the margin outside it available to the video controls.
        Some(
            container(opaque(content))
                .padding(
                    iced::Padding::ZERO
                        .left(24. * s)
                        .top(note + (if brief { 68. } else { 90. }) * s),
                )
                .into(),
        )
    }
}
