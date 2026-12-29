use crate::{
    contract::{PlaybackEventSignal, PlaybackTarget},
    messages::PlayerMessage,
    state::SeekAmounts,
};
use futures::{StreamExt, stream::BoxStream};
use iced_core::{
    Event,
    event::Status,
    keyboard::{self, Key, Modifiers, key::Named},
    mouse, window,
};
use iced_futures::{Subscription, backend::default::time, event};

/// State snapshot needed to compose playback subscriptions.
#[derive(Debug, Clone, Default)]
pub struct PlaybackSubscriptionState {
    /// The Iced window owning the playback pointer surface, not other app windows.
    pub input_window: Option<window::Id>,
    pub seek_dragging: bool,
    /// A held key may rewind to zero. Only a new press crosses into the ending.
    pub rewind_boundary: bool,
    pub is_player_view: bool,
    /// An in-process session owns an Iced/native presentation surface.
    pub has_internal_video: bool,
    /// Any backend snapshot currently represents an active lifecycle.
    pub has_active_playback: bool,
    pub playback_target: Option<PlaybackTarget>,
    pub controls_visible: bool,
    pub event_signal: Option<PlaybackEventSignal>,
    pub is_playing: bool,
    pub tenfoot_mode: bool,
    pub keyboard_owned_by_overlay: bool,
    /// Configured distances for the arrow-key seek shortcuts.
    pub seek_amounts: SeekAmounts,
    pub cue_shortcut: Option<crate::cues::Input>,
}

/// Creates all core playback subscriptions (keyboard + overlay timers).
pub fn subscription(
    state: PlaybackSubscriptionState,
) -> Subscription<PlayerMessage> {
    let mut subs = vec![];

    // MouseArea deliberately ignores releases outside its bounds or captured
    // by a child. Observe capture loss independently of widget event status,
    // while retaining the normal in-bounds widget release/commit path.
    if state.seek_dragging
        && let Some(window) = state.input_window
    {
        subs.push(
            event::listen_with(|event, status, id| Some((event, status, id)))
                .with(window)
                .filter_map(|(window, (event, status, id))| {
                    seek_capture_event(window, id, event, status)
                }),
        );
    }

    // Only run the controls visibility timer when the Iced overlay is visible
    // over an in-process presentation surface.
    if state.is_player_view
        && state.has_internal_video
        && state.controls_visible
    {
        subs.push(
            time::every(std::time::Duration::from_millis(500))
                .map(|_| PlayerMessage::CheckControlsVisibility),
        );
    }

    // Native control planes wake Iced only after copied events are queued. The
    // composited Vulkan target also uses this coalesced signal for libmpv frame
    // updates, so each wake drains state and schedules the corresponding Iced
    // redraw without a free-running timer.
    if state.has_internal_video
        && let Some(event_signal) = state.event_signal.clone()
    {
        subs.push(Subscription::run_with(event_signal, playback_event_stream));
    }

    // A native-root presenter follows an mpv-owned OS window. Moving,
    // minimizing, changing Spaces, or crossing a DPI boundary need not change
    // Iced's slot revision or emit an mpv property event, so refresh the
    // platform relationship while the integrated session is active.
    if state.has_internal_video
        && state.has_active_playback
        && state.playback_target == Some(PlaybackTarget::MPV_INTEGRATED)
    {
        subs.push(
            time::every(std::time::Duration::from_millis(16))
                .map(|_| PlayerMessage::NativePresenterRefresh),
        );
    }

    if state.is_player_view && state.has_active_playback && state.is_playing {
        subs.push(
            time::every(std::time::Duration::from_secs(10))
                .map(|_| PlayerMessage::ProgressHeartbeat),
        );
    }

    // Player specific keyboard control. 10-foot mode owns its own
    // spatial-navigation handler so desktop seek/volume shortcuts do not
    // compete with overlay focus movement.
    if !state.tenfoot_mode {
        subs.push(keyboard_shortcuts(state));
    }

    Subscription::batch(subs)
}

fn seek_capture_event(
    input_window: window::Id,
    event_window: window::Id,
    event: Event,
    status: Status,
) -> Option<PlayerMessage> {
    if input_window != event_window {
        return None;
    }
    match event {
        Event::Mouse(mouse::Event::CursorLeft)
        | Event::Window(window::Event::Unfocused) => {
            Some(PlayerMessage::SeekDragCancelled)
        }
        // Another widget can mark Captured even after MouseArea published its
        // normal release. Pinned Iced drains widget messages before subscription
        // output, so cancellation is a no-op after that release clears dragging.
        // Ignored releases remain exclusively on the normal widget path.
        Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
            if status == Status::Captured =>
        {
            Some(PlayerMessage::SeekDragCancelled)
        }
        _ => None,
    }
}

fn playback_event_stream(
    signal: &PlaybackEventSignal,
) -> BoxStream<'static, PlayerMessage> {
    let signal = signal.clone();
    // Reconcile on subscription entry too: the previous subscription may have
    // received a wake but been canceled before delivering its Iced message.
    futures::stream::once(async { PlayerMessage::PlaybackEventsReady })
        .chain(futures::stream::unfold(signal, |signal| async move {
            signal
                .wait()
                .await
                .then_some((PlayerMessage::PlaybackEventsReady, signal))
        }))
        .boxed()
}

fn keyboard_shortcuts(
    state: PlaybackSubscriptionState,
) -> Subscription<PlayerMessage> {
    if state.tenfoot_mode || state.keyboard_owned_by_overlay {
        return Subscription::none();
    }

    if !(state.is_player_view && state.has_internal_video) {
        return Subscription::none();
    }

    let Some(window) = state.input_window else {
        return Subscription::none();
    };
    let keys = PlayerKeys {
        amounts: state.seek_amounts,
        rewind_boundary: state.rewind_boundary,
        cue: state.cue_shortcut,
    };
    event::listen_with(|event, status, id| Some((event, status, id)))
        .with((window, keys))
        .filter_map(|((window, keys), (event, status, id))| {
            player_key_event(window, id, event, status, keys)
        })
}

#[derive(Clone, Copy, Debug, Default, Hash)]
struct PlayerKeys {
    amounts: SeekAmounts,
    rewind_boundary: bool,
    cue: Option<crate::cues::Input>,
}

fn player_key_event(
    input_window: window::Id,
    event_window: window::Id,
    event: Event,
    status: Status,
    keys: PlayerKeys,
) -> Option<PlayerMessage> {
    if input_window != event_window || status == Status::Captured {
        return None;
    }
    let Event::Keyboard(keyboard::Event::KeyPressed {
        key,
        modifiers,
        repeat,
        ..
    }) = event
    else {
        return None;
    };
    match &key {
        Key::Named(Named::Escape) if repeat => None,
        // Only a plain Left belongs to Previous ending, even if the
        // configured fine and ordinary seek distances happen to match.
        Key::Named(Named::ArrowLeft)
            if keys.rewind_boundary && modifiers.is_empty() =>
        {
            None
        }
        Key::Character(c)
            if c.as_str().eq_ignore_ascii_case("j")
                && modifiers.is_empty()
                && !repeat =>
        {
            keys.cue.map(PlayerMessage::Cue)
        }
        _ => handle_player_key_press(key, modifiers, keys.amounts),
    }
}

/// Every key that does something in the player, for the list in Player
/// Settings. Some channels cannot skip, and not every film has a story.
pub fn shortcuts(
    skips: bool,
    story: bool,
) -> Vec<(&'static str, &'static str)> {
    let mut keys = vec![("Space", "Play or pause")];
    if skips {
        keys.push(("← →", "Skip back or ahead"));
        keys.push(("Shift + ← →", "Skip a little"));
    } else {
        keys.push(("← →", "Not in this channel"));
    }
    keys.extend([
        ("↑ ↓", "Volume up or down"),
        ("M", "Mute"),
        ("F or F11", "Full screen"),
        ("S", "Subtitles on or off"),
        ("Shift + S", "Choose subtitles"),
        ("A", "Next audio track"),
    ]);
    if story {
        keys.push(("R", "Story"));
    }
    keys.push(("Esc", "Back"));
    keys
}

fn handle_player_key_press(
    key: Key,
    modifiers: Modifiers,
    amounts: SeekAmounts,
) -> Option<PlayerMessage> {
    match key {
        Key::Named(Named::Space) => Some(PlayerMessage::PlayPause),
        Key::Named(Named::ArrowLeft) => {
            if modifiers.shift() {
                Some(PlayerMessage::SeekRelative(-amounts.backward_fine))
            } else {
                Some(PlayerMessage::SeekRelative(-amounts.backward_coarse))
            }
        }
        Key::Named(Named::ArrowRight) => {
            if modifiers.shift() {
                Some(PlayerMessage::SeekRelative(amounts.forward_fine))
            } else {
                Some(PlayerMessage::SeekRelative(amounts.forward_coarse))
            }
        }
        Key::Named(Named::ArrowUp) => Some(PlayerMessage::AdjustVolume(0.05)),
        Key::Named(Named::ArrowDown) => {
            Some(PlayerMessage::AdjustVolume(-0.05))
        }
        Key::Named(Named::Escape) => Some(PlayerMessage::NavigateBack),
        Key::Character(c)
            if c.as_str().eq_ignore_ascii_case("r")
                && !modifiers.control()
                && !modifiers.alt()
                && !modifiers.logo() =>
        {
            Some(PlayerMessage::Story(if modifiers.shift() {
                crate::story::Action::Exchange
            } else {
                crate::story::Action::Open
            }))
        }
        Key::Character(c) if c.as_str() == "f" || c.as_str() == "F" => {
            Some(PlayerMessage::ToggleFullscreen)
        }
        Key::Named(Named::F11) => Some(PlayerMessage::ToggleFullscreen),
        Key::Character(c) if c.as_str() == "m" || c.as_str() == "M" => {
            Some(PlayerMessage::ToggleMute)
        }
        Key::Character(c) if c.as_str() == "s" || c.as_str() == "S" => {
            if modifiers.shift() {
                Some(PlayerMessage::ToggleSubtitleMenu)
            } else {
                Some(PlayerMessage::CycleSubtitleSimple)
            }
        }
        Key::Character(c) if c.as_str() == "a" || c.as_str() == "A" => {
            Some(PlayerMessage::CycleAudioTrack)
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use std::{sync::mpsc, time::Duration};

    use super::*;
    use crate::contract::SessionGeneration;

    #[test]
    fn desktop_back_key_respects_window_capture_and_repeat() {
        use iced_core::keyboard::key::{Code, Physical};
        let owner = window::Id::unique();
        let other = window::Id::unique();
        let event = |repeat| {
            Event::Keyboard(keyboard::Event::KeyPressed {
                key: Key::Named(Named::Escape),
                modified_key: Key::Named(Named::Escape),
                physical_key: Physical::Code(Code::Escape),
                location: keyboard::Location::Standard,
                modifiers: Modifiers::default(),
                text: None,
                repeat,
            })
        };
        assert!(matches!(
            player_key_event(
                owner,
                owner,
                event(false),
                Status::Ignored,
                PlayerKeys::default()
            ),
            Some(PlayerMessage::NavigateBack)
        ));
        assert!(
            player_key_event(
                owner,
                other,
                event(false),
                Status::Ignored,
                PlayerKeys::default()
            )
            .is_none()
        );
        assert!(
            player_key_event(
                owner,
                owner,
                event(false),
                Status::Captured,
                PlayerKeys::default()
            )
            .is_none()
        );
        assert!(
            player_key_event(
                owner,
                owner,
                event(true),
                Status::Ignored,
                PlayerKeys::default()
            )
            .is_none()
        );
    }

    #[test]
    fn an_opening_and_previous_ending_have_distinct_shortcuts() {
        use crate::cues::{Action, Input};
        use iced_core::keyboard::key::{Code, Physical};
        use uuid::Uuid;

        let owner = window::Id::unique();
        let cue = Input {
            visit: Uuid::new_v4(),
            action: Action::Activate(Uuid::new_v4()),
        };
        let keys = PlayerKeys {
            rewind_boundary: true,
            cue: Some(cue),
            ..Default::default()
        };
        let press = |key: Key, modifiers, repeat, status| {
            let code = match &key {
                Key::Named(Named::ArrowLeft) => Code::ArrowLeft,
                _ => Code::KeyJ,
            };
            let event = Event::Keyboard(keyboard::Event::KeyPressed {
                modified_key: key.clone(),
                key,
                physical_key: Physical::Code(code),
                location: keyboard::Location::Standard,
                modifiers,
                text: None,
                repeat,
            });
            player_key_event(owner, owner, event, status, keys)
        };
        let letter = Key::Character("j".into());
        let plain = Modifiers::default();
        assert!(matches!(
            press(letter.clone(), plain, false, Status::Ignored),
            Some(PlayerMessage::Cue(actual)) if actual == cue
        ));
        assert!(press(letter.clone(), plain, true, Status::Ignored).is_none());
        assert!(
            press(letter.clone(), plain, false, Status::Captured).is_none()
        );
        assert!(
            press(letter, Modifiers::CTRL, false, Status::Ignored).is_none()
        );
        let left = Key::Named(Named::ArrowLeft);
        assert!(press(left.clone(), plain, false, Status::Ignored).is_none());
        assert!(matches!(
            press(left, Modifiers::SHIFT, false, Status::Ignored),
            Some(PlayerMessage::SeekRelative(amount)) if amount == -keys.amounts.backward_fine
        ));
    }

    fn seek_for(
        key: Named,
        modifiers: Modifiers,
        amounts: SeekAmounts,
    ) -> Option<f64> {
        match handle_player_key_press(Key::Named(key), modifiers, amounts) {
            Some(PlayerMessage::SeekRelative(seconds)) => Some(seconds),
            _ => None,
        }
    }

    #[test]
    fn story_shortcut_leaves_modified_keys_to_the_host() {
        let press = |modifiers| {
            handle_player_key_press(
                Key::Character("r".into()),
                modifiers,
                SeekAmounts::default(),
            )
        };
        assert!(matches!(
            press(Modifiers::default()),
            Some(PlayerMessage::Story(crate::story::Action::Open))
        ));
        assert!(matches!(
            press(Modifiers::SHIFT),
            Some(PlayerMessage::Story(crate::story::Action::Exchange))
        ));
        for modifiers in [Modifiers::CTRL, Modifiers::ALT, Modifiers::LOGO] {
            assert!(press(modifiers).is_none());
        }
    }

    #[test]
    fn the_list_of_shortcuts_has_every_key_and_no_other() {
        let listed: Vec<_> = shortcuts(true, true)
            .into_iter()
            .flat_map(|(keys, _)| keys.split_whitespace())
            .collect();
        let letters = ('a'..='z').map(|letter| {
            let word = letter.to_ascii_uppercase().to_string();
            (Key::Character(letter.to_string().into()), word)
        });
        let named = [
            (Named::Space, "Space"),
            (Named::Escape, "Esc"),
            (Named::ArrowLeft, "←"),
            (Named::ArrowRight, "→"),
            (Named::ArrowUp, "↑"),
            (Named::ArrowDown, "↓"),
            (Named::F11, "F11"),
            (Named::Enter, "Enter"),
            (Named::Tab, "Tab"),
            (Named::Backspace, "Backspace"),
            (Named::Delete, "Delete"),
            (Named::Home, "Home"),
            (Named::End, "End"),
            (Named::PageUp, "Page"),
        ]
        .map(|(key, word)| (Key::Named(key), word.to_owned()));
        for (key, word) in letters.chain(named) {
            let known = handle_player_key_press(
                key,
                Modifiers::default(),
                SeekAmounts::default(),
            );
            assert_eq!(known.is_some(), listed.contains(&&*word), "{word}");
        }
    }

    #[test]
    fn player_key_press_uses_configured_seek_amounts() {
        let amounts = SeekAmounts {
            forward_coarse: 10.0,
            backward_coarse: 20.0,
            forward_fine: 3.0,
            backward_fine: 4.0,
        };
        let none = Modifiers::default();
        let shift = Modifiers::SHIFT;
        assert_eq!(seek_for(Named::ArrowRight, none, amounts), Some(10.0));
        assert_eq!(seek_for(Named::ArrowRight, shift, amounts), Some(3.0));
        assert_eq!(seek_for(Named::ArrowLeft, none, amounts), Some(-20.0));
        assert_eq!(seek_for(Named::ArrowLeft, shift, amounts), Some(-4.0));
    }

    #[test]
    fn player_key_default_seek_amounts_match_constants() {
        use crate::constants::seeking::*;
        let amounts = SeekAmounts::default();
        let none = Modifiers::default();
        let shift = Modifiers::SHIFT;
        assert_eq!(
            seek_for(Named::ArrowRight, none, amounts),
            Some(SEEK_FORWARD_COURSE)
        );
        assert_eq!(
            seek_for(Named::ArrowRight, shift, amounts),
            Some(SEEK_FORWARD_FINE)
        );
        assert_eq!(
            seek_for(Named::ArrowLeft, none, amounts),
            Some(SEEK_BACKWARD_COURSE)
        );
        assert_eq!(
            seek_for(Named::ArrowLeft, shift, amounts),
            Some(SEEK_BACKWARD_FINE)
        );
    }

    #[test]
    fn player_key_listener_identity_follows_seek_amounts() {
        use std::hash::{BuildHasher, RandomState};
        let hasher = RandomState::new();
        let default = SeekAmounts::default();
        let changed = SeekAmounts {
            forward_coarse: 10.0,
            ..default
        };
        assert_ne!(hasher.hash_one(default), hasher.hash_one(changed));
    }

    #[test]
    fn seek_drag_capture_cleanup_is_window_scoped_and_preserves_normal_release()
    {
        let owner = window::Id::unique();
        let other = window::Id::unique();
        let left_release =
            || Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left));
        for status in [Status::Ignored, Status::Captured] {
            for event in [
                Event::Mouse(mouse::Event::CursorLeft),
                Event::Window(window::Event::Unfocused),
            ] {
                assert!(
                    seek_capture_event(owner, other, event.clone(), status)
                        .is_none()
                );
                assert!(matches!(
                    seek_capture_event(owner, owner, event, status),
                    Some(PlayerMessage::SeekDragCancelled)
                ));
            }
        }
        assert!(
            seek_capture_event(owner, owner, left_release(), Status::Ignored)
                .is_none()
        );
        assert!(matches!(
            seek_capture_event(owner, owner, left_release(), Status::Captured),
            Some(PlayerMessage::SeekDragCancelled)
        ));
        assert!(
            seek_capture_event(owner, other, left_release(), Status::Captured)
                .is_none()
        );
        // Entering a window is not a reason to cancel a new valid drag.
        assert!(
            seek_capture_event(
                owner,
                owner,
                Event::Mouse(mouse::Event::CursorEntered),
                Status::Ignored
            )
            .is_none()
        );
    }

    #[tokio::test]
    async fn native_event_stream_wakes_once_and_ends_on_disconnect() {
        let (sender, receiver) = mpsc::sync_channel(1);
        let signal =
            PlaybackEventSignal::new(SessionGeneration::INITIAL, receiver);
        let mut stream = playback_event_stream(&signal);

        assert!(matches!(
            stream.next().await,
            Some(PlayerMessage::PlaybackEventsReady)
        ));

        sender.try_send(()).unwrap();
        let message =
            tokio::time::timeout(Duration::from_secs(1), stream.next())
                .await
                .expect("event signal wakes subscription")
                .expect("signal stream remains open");
        assert!(matches!(message, PlayerMessage::PlaybackEventsReady));

        drop(sender);
        assert!(
            tokio::time::timeout(Duration::from_secs(1), stream.next())
                .await
                .expect("disconnect wakes waiter")
                .is_none()
        );
    }

    #[tokio::test]
    async fn restarted_subscription_reconciles_then_receives_its_only_wake() {
        let (sender, receiver) = mpsc::sync_channel(1);
        let signal =
            PlaybackEventSignal::new(SessionGeneration::INITIAL, receiver);
        let mut old = playback_event_stream(&signal);
        assert!(matches!(
            old.next().await,
            Some(PlayerMessage::PlaybackEventsReady)
        ));
        assert!(futures::poll!(old.next()).is_pending());
        drop(old);
        sender.try_send(()).unwrap();

        let mut replacement = playback_event_stream(&signal);
        assert!(matches!(
            replacement.next().await,
            Some(PlayerMessage::PlaybackEventsReady)
        ));
        assert!(matches!(
            tokio::time::timeout(Duration::from_secs(1), replacement.next())
                .await
                .expect("retained wake reaches replacement"),
            Some(PlayerMessage::PlaybackEventsReady)
        ));
        drop(sender);
        assert!(
            tokio::time::timeout(Duration::from_secs(1), replacement.next())
                .await
                .expect("replacement ends after disconnect")
                .is_none()
        );
    }
}
