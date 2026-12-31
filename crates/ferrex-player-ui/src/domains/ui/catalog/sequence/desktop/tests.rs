use super::*;
use crate::{
    domains::settings::update::refresh_scaled_runtime,
    testing::{connection, stage::Stage},
};
use ferrex_player_kit::focus;
use iced::keyboard::{Modifiers, key::Named};
use iced::widget::Id;

fn page(state: &State) -> View<'_> {
    let s = state.catalog.output().unwrap();
    let d = s.detail.as_ref().unwrap();
    Player::new(state, s).page(state.window_size, d, d.media.as_ref().unwrap())
}

#[tokio::test]
async fn keyboard_reaches_a_repeated_track_below_the_fold() {
    let mut state = State::new("http://127.0.0.1:1".into());
    connection::sign_in(&mut state);
    drop(discover(&mut state));
    let s = state.catalog.surface.as_mut().unwrap();
    let summary = CatalogTitle {
        target: CatalogTarget {
            library: Uuid::from_u128(1).to_string(),
            item: Uuid::from_u128(2).to_string(),
        },
        title:
            "A long track title with the same recording in several positions"
                .into(),
        kind: "music.recording".into(),
        byline: Some("Artist".into()),
        available: true,
        revision: 1,
        cover_path: None,
        gap_from: None,
    };
    assert!(s.sequence.lineup.insert(vec![summary.clone(); 245], false));
    s.sequence.expanded = true;
    s.detail = Some(CatalogDetail {
        overview: None,
        summary,
        media: Some(CatalogNotes::default()),
        themes: vec![],
        collection_video: None,
        orderings: vec![],
        choices: vec![],
        credits: vec![],
        more_credits: false,
        artwork: vec![],
        uploaded: None,
        published_on: None,
        album: None,
    });
    let mut stage = Stage::new(1440., 900.);
    for (scale, size) in [
        (1., Size::new(1440., 900.)),
        (1.5, Size::new(1000., 700.)),
        (1., Size::new(500., 540.)),
    ] {
        state.window_size = size;
        state.domains.ui.state.scaling_context.set_user_scale(scale);
        refresh_scaled_runtime(&mut state);
        stage.reset(size);
        for key in ["music-play-pause", "music-queue", "music-minimize"] {
            assert!(
                stage.find(page(&state), Id::new(key)).is_some(),
                "{key} at {size:?}"
            );
        }
        stage.operate(page(&state), focus::on::<()>("queue-track-39"));
        assert!(
            stage
                .find(page(&state), Id::new("queue-track-39"))
                .is_some()
        );
        let messages =
            stage.key(page(&state), Named::Enter, Modifiers::empty());
        assert!(matches!(
            messages.as_slice(),
            [DomainMessage::Ui(UiMessage::Catalog(Message::Transport(
                _,
                Transport::Choose(39)
            )))]
        ));
        assert_eq!(
            state
                .catalog
                .output()
                .unwrap()
                .sequence
                .lineup
                .current()
                .unwrap()
                .number,
            1
        );
    }
}
