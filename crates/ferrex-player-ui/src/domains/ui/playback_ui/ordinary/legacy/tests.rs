use super::*;
use crate::{
    domains::ui::{
        messages::UiMessage,
        playback_ui::{PlaybackMessage, ordinary::Message as OrdinaryMessage},
    },
    state::InterfaceMode,
};
use ferrex_player_playback::contract::EndReason;

fn emitted(
    state: &mut State,
    stamp: Stamp,
    media: MediaID,
    position: f64,
) -> DomainUpdateResult {
    let wrapped = wrap(
        Some(stamp),
        DomainMessage::Media(MediaMessage::SendProgressUpdateWithData(
            media, position, 100.0,
        )),
    );
    let DomainMessage::Ui(UiMessage::Playback(PlaybackMessage::Ordinary(
        OrdinaryMessage::Legacy(message),
    ))) = wrapped
    else {
        panic!("production port progress must carry its originating delivery");
    };
    update(state, message)
}

#[tokio::test]
async fn ordinary_legacy_same_title_new_external_or_tenfoot_delivery_keeps_progress_and_refuses_old_callbacks()
 {
    for (mode, external) in [
        (InterfaceMode::Desktop, true),
        (InterfaceMode::TenFoot, false),
    ] {
        let (mut state, begin, binding) = super::super::tests::fixture().await;
        let media = binding.media_id;
        state.domains.player.state.current_media_id = Some(media);
        state.domains.player.state.current_media =
            Some(begin.start.media.clone());
        state.domains.player.state.is_loading_video = true;
        after_player_update(&mut state);
        let old = capture(&mut state).unwrap();
        // This is the actual typed admission hook, which revokes all older
        // legacy delivery tokens for A while retaining the identified-media set.
        retain_identified_item(&mut state, media);
        state.domains.player.state.identified_playback =
            Some(IdentifiedPlaybackBinding::Ordinary(binding));
        after_player_update(&mut state);
        assert_eq!(
            emitted(&mut state, old.clone(), media, 99.0).task.units(),
            0
        );

        // Use the real compatibility start/root player adapter for the fresh
        // same-account A delivery, after the identified exit has settled.
        state.domains.player.state.reset();
        state.interface_mode = mode;
        let mut start = begin.start;
        start.attempt = state.domains.player.state.playback_attempt;
        start.external = external;
        let _ = super::super::install(&mut state, start, None);
        let new = capture(&mut state)
            .expect("accepted compatibility start has distinct provenance");
        assert_ne!(old.delivery, new.delivery);
        assert_ne!(old.attempt, new.attempt);
        assert!(state.ordinary_playback.identified_media.contains(&media));
        assert_eq!(
            emitted(&mut state, old.clone(), media, 99.0).task.units(),
            0
        );
        assert!(emitted(&mut state, new.clone(), media, 34.0).task.units() > 0);

        let mut wrong_attempt = new.clone();
        wrong_attempt.attempt = old.attempt;
        assert_eq!(
            emitted(&mut state, wrong_attempt, media, 99.0).task.units(),
            0
        );
        let mut wrong_generation = new.clone();
        wrong_generation.generation = new.generation.wrapping_add(123);
        assert_eq!(
            emitted(&mut state, wrong_generation, media, 99.0)
                .task
                .units(),
            0
        );

        let _ = update(
            &mut state,
            Message::Completed {
                stamp: new,
                value: MediaMessage::ProgressUpdateSent(media, 34.0, 100.0),
            },
        );
        assert_eq!(state.domains.media.state.last_progress_sent, 34.0);
        let _ = update(
            &mut state,
            Message::Completed {
                stamp: old,
                value: MediaMessage::ProgressUpdateSent(media, 99.0, 100.0),
            },
        );
        assert_eq!(state.domains.media.state.last_progress_sent, 34.0);
    }
}

#[tokio::test]
async fn ordinary_legacy_external_mpv_exit_keeps_delivery_for_final_progress() {
    let (mut state, begin, binding) = super::super::tests::fixture().await;
    let media = binding.media_id;
    let player = &mut state.domains.player.state;
    player.current_media_id = Some(media);
    player.current_media = Some(begin.start.media.clone());
    player.is_loading_video = true;
    after_player_update(&mut state);
    let started = capture(&mut state).unwrap();

    // While mpv runs only its process handle keeps the delivery live. The
    // PollExternalMpv turn that sees the exit drops the handle and keeps the
    // final snapshot for ExternalPlaybackFinished in the next turn.
    let player = &mut state.domains.player.state;
    player.is_loading_video = false;
    player.is_resolving_stream_url = false;
    let generation = player.playback_generation.next().unwrap();
    player.playback_generation = generation;
    player.begin_external_playback(generation, 0.0, 100.0, false);
    player.finish_external_playback(42.0, 100.0, false, EndReason::Closed);
    assert!(player.video_opt.is_none());
    assert!(player.external_mpv_handle.is_none());
    after_player_update(&mut state);

    // ExternalPlaybackEnded reports the final sample through the port.
    let last = capture(&mut state)
        .expect("the external exit turn still stamps its final progress");
    assert_eq!(last.delivery, started.delivery);
    state.domains.player.state.clear_external_playback();
    after_player_update(&mut state);
    assert!(capture(&mut state).is_none());
    assert!(emitted(&mut state, last, media, 42.0).task.units() > 0);
}
