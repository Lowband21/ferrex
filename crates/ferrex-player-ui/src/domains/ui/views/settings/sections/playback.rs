//! What happens while something plays.

use super::{changed, tuner, untuned};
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
    Icon, Ink, Kit, Type, action, dialog, dialog::Dialog, icon, label,
    segments, setting, space, statement, switch,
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
    .help(if next {
        "The next episode starts automatically. To wait just once, choose \
         Stop after this episode in the player."
    } else {
        "When another episode follows, choose Play next episode or Done."
    });
    let next_one = changed(next_one, (!next).then(|| turn(true)));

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
            "The player buttons use these amounts too. For the first three \
             seconds after an episode changes, Left opens the previous ending.",
            [&SKIP_BACK, &SKIP_FORWARD],
        ))
        .push(skip(
            state,
            kit,
            "Skip a little",
            "With Shift and the arrow keys.",
            [&NUDGE_BACK, &NUDGE_FORWARD],
        ))
        .push(skips(kit, settings.playback.cues))
        // Not every server has it, so nothing may come after it.
        .push(story::row(state).map(|panel| story_row(kit, panel)));
    super::super::scrolls(state, kit, rows)
}

/// These choices apply on this desktop even before opening a video.
fn skips<'a>(
    kit: &Kit,
    prefs: ferrex_client_core::playback::cues::Preferences,
) -> Element<'a, UiMessage> {
    use ferrex_client_core::playback::cues::Mode;
    let choose = |mode| {
        UiMessage::from(SettingsUiMessage::Playback(
            PlaybackMessage::SetOpening(mode),
        ))
    };
    let modes = segments(
        kit,
        [
            (Mode::Off, "Off"),
            (Mode::Ask, "Ask"),
            (Mode::AfterFirst, "Watch once"),
            (Mode::Automatic, "Auto"),
        ],
        &prefs.opening,
        choose,
    )
    .id("settings-opening-skips");
    let help = match prefs.opening {
        Mode::Off => "Hide the opening button.",
        Mode::Ask => {
            "Show Skip opening when a safe jump is available. Press J to skip or undo."
        }
        Mode::AfterFirst => {
            "Ask until you watch this version of the opening through during this sign-in. Then give you five seconds to cancel."
        }
        Mode::Automatic => {
            "Skip verified openings after five seconds. Choose Stay to cancel."
        }
    };
    let opening = setting(kit, "Openings", modes).help(help);
    let mut rows = Column::new()
        .push(statement(kit, "Skips & scenes").note("On this device", Ink::Dim))
        .push(changed(
            opening,
            (prefs.opening != Mode::Ask).then(|| choose(Mode::Ask)),
        ));
    let switches: [(_, _, _, _, fn(bool) -> PlaybackMessage); 4] = [
        (
            "Recap button",
            "recaps",
            prefs.recap,
            true,
            PlaybackMessage::ShowRecaps,
        ),
        (
            "Ending song button",
            "endings",
            prefs.ending,
            true,
            PlaybackMessage::ShowEndings,
        ),
        (
            "Credits button",
            "credits",
            prefs.credits,
            true,
            PlaybackMessage::ShowCredits,
        ),
        (
            "Scene hints",
            "scene-hints",
            prefs.hints,
            false,
            PlaybackMessage::ShowSceneHints,
        ),
    ];
    for (name, key, on, usual, action) in switches {
        let toggle =
            move |on| UiMessage::from(SettingsUiMessage::Playback(action(on)));
        let control = switch(kit, on, toggle).id(format!("settings-{key}"));
        let mut row = setting(kit, name, control);
        if key == "scene-hints" {
            row = row.help("Say Jump to scene when there’s more to see. Extra scenes stays available in the player and on the title.");
        }
        rows = rows.push(changed(row, (on != usual).then(|| toggle(usual))));
    }
    rows.into()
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
