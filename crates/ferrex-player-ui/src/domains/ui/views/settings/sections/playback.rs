//! What happens while something plays.

use super::{below, changed, tuner, untuned};
use crate::{
    domains::{
        settings::{
            sections::playback::PlaybackMessage,
            story, subtitles,
            tuning::{
                NUDGE_BACK, NUDGE_FORWARD, SKIP_BACK, SKIP_FORWARD, Tuning,
            },
        },
        ui::{messages::UiMessage, settings_ui::SettingsUiMessage},
    },
    state::State,
};
use ferrex_core::api::types::playback_defaults::SubtitleMode;
use ferrex_player_kit::{
    Icon, Ink, Kit, Type, action, attention, dialog, dialog::Dialog, icon,
    label, segments, setting, space, statement, switch,
};
use iced::{
    Alignment, Element, Length,
    widget::{Column, Row},
};

pub(in super::super) fn playback<'a>(
    state: &'a State,
    kit: &Kit,
) -> Element<'a, UiMessage> {
    let settings = &state.domains.settings;
    let preference = &settings.subtitles;
    let saving = preference.saving();
    let mode = saving.unwrap_or_else(|| subtitles::mode(state));
    let choose = |mode| {
        SettingsUiMessage::SubtitlePreference(subtitles::Message::Select(mode))
            .into()
    };
    let modes = segments(
        kit,
        [
            (SubtitleMode::Auto, "Automatic"),
            (SubtitleMode::On, "On"),
            (SubtitleMode::Off, "Off"),
        ],
        &mode,
        choose,
    )
    .id("settings-subtitles")
    .disabled(saving.is_some());
    let meaning = match mode {
        SubtitleMode::Auto => {
            "On when the sound is in another language than your library. This \
             goes with your account to every device."
        }
        SubtitleMode::On => {
            "On whenever there are some in the language of your library. This \
             goes with your account to every device."
        }
        SubtitleMode::Off => {
            "Off until you turn them on. This goes with your account to \
             every device."
        }
    };
    let subtitles = setting(kit, "Subtitles", modes).help(meaning);
    let subtitles = if saving.is_some() {
        let words = label(kit, "Saving…").size(Type::Small).ink(Ink::Dim);
        subtitles.aside(words)
    } else {
        let usual = mode == SubtitleMode::Auto;
        changed(subtitles, (!usual).then(|| choose(SubtitleMode::Auto)))
    };

    let next = settings.playback.auto_play_next;
    let turn = |on| {
        let message = PlaybackMessage::SetAutoPlayNext(on);
        SettingsUiMessage::Playback(message).into()
    };
    let next_one = setting(
        kit,
        "Play the next episode",
        switch(kit, next, turn).id("settings-next-episode"),
    )
    .help("It starts by itself when an episode is over.");
    let next_one = changed(next_one, (!next).then(|| turn(true)));

    let failed = preference.error.as_deref().map(|error| {
        let again =
            SettingsUiMessage::SubtitlePreference(subtitles::Message::Refresh);
        let again = action(kit, "Ask again").bare().on_press(again.into());
        attention(kit, "The server did not keep your subtitles", error)
            .action(again)
            .into()
    });
    let rows = Column::new()
        .push(
            statement(kit, "Playback").note("Changes count at once", Ink::Dim),
        )
        .push(subtitles)
        .push(next_one)
        .push(skip(
            state,
            kit,
            "Skip with the arrow keys",
            "The buttons in the player skip as far.",
            [&SKIP_BACK, &SKIP_FORWARD],
        ))
        .push(skip(
            state,
            kit,
            "Skip a little",
            "With Shift and the arrow keys.",
            [&NUDGE_BACK, &NUDGE_FORWARD],
        ))
        // Not every server has it, so nothing may come after it.
        .push(story::row(state).map(|panel| story_row(kit, panel)));
    let page = super::super::scrolls(state, kit, rows);
    below(failed, page)
}

/// Whether the server remembers which scenes this account has seen.
fn story_row<'a>(kit: &Kit, panel: story::Panel) -> Element<'a, UiMessage> {
    // While the server is asked, a busy action keeps the keyboard for the
    // next one.
    let waits = panel.buttons.is_empty().then(|| {
        action(kit, "Check Story status")
            .id("settings-story-waits")
            .busy(true)
    });
    let ways = panel.buttons.into_iter().map(|(name, words, message)| {
        action(kit, words)
            .id(format!("settings-{name}"))
            .on_press(SettingsUiMessage::Story(message).into())
    });
    let ways = waits.into_iter().chain(ways).map(Element::from);
    let ways = Row::with_children(ways)
        .spacing(kit.px(space::SMALL))
        .wrap();
    setting(kit, "Story", ways).help(panel.text).plain().into()
}

/// Asks before the server forgets everything that Story knows.
pub(in super::super) fn leaving_story<'a>(
    state: &State,
    kit: &Kit,
) -> Option<Dialog<'a, UiMessage>> {
    let send = |message| UiMessage::from(SettingsUiMessage::Story(message));
    let [keep, erase] = story::asked(state)?.map(send);
    let stay = action(kit, "Keep Story on")
        .id("settings-story-cancel")
        .on_press(keep.clone());
    let leave = action(kit, "Turn off and delete")
        .danger()
        .id("settings-story-erase")
        .on_press(erase);
    let dialog = dialog(kit, "Turn off Story?", keep)
        .say(
            "The server deletes your played ranges, saved edits and edit \
             progress, for all your devices. Export any edits you want to \
             keep first. Your ordinary watch history stays.",
        )
        .action(stay)
        .action(leave)
        .starts_on("settings-story-cancel");
    Some(dialog)
}

/// How far a key skips back and forward, on both sides of the place where
/// the film is.
fn skip<'a>(
    state: &State,
    kit: &Kit,
    name: &'static str,
    help: &'static str,
    [back, forward]: [&'static Tuning; 2],
) -> Element<'a, UiMessage> {
    let config = &state.runtime_config;
    let amount = |tuning: &Tuning| {
        label(kit, tuning.say(tuning.amount(config))).width(kit.px(44.0))
    };
    let line = Row::new()
        .push(amount(back).right())
        .push(tuner(kit, config, back).mirrored())
        .push(icon(kit, Icon::Play).size(13.0).ink(Ink::Dim))
        .push(tuner(kit, config, forward))
        .push(amount(forward))
        .spacing(kit.px(space::SMALL))
        .align_y(Alignment::Center)
        .width(Length::Fill);
    let row = setting(kit, name, line).help(help);
    changed(row, untuned(config, [back, forward])).into()
}
