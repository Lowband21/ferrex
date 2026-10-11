use super::*;
fn ready() -> Background {
    let (source, pair) = crate::infra::background::tests::fixture();
    Background {
        loaded: true,
        selected_source: Some(source),
        selected: pair,
        ..Background::default()
    }
}
#[test]
fn stale_material_and_cancelled_pattern_results_cannot_replace_visible_state() {
    let mut bg = ready();
    let original = bg.selected.clone();
    let fence = bg.fence(Target::Selected, &bg.structure);
    bg.hue.revision = 1;
    bg.hue.turn = 14564;
    bg.event(Event::Material {
        target: Target::Selected,
        fence,
        pair: original.clone(),
        cache_error: None,
    });
    assert!(Arc::ptr_eq(&bg.selected, &original));
    bg.generate(17);
    let recipe = bg.candidate.as_ref().unwrap().recipe.clone();
    let fence = bg.fence(Target::Candidate, &recipe);
    bg.discard();
    bg.event(Event::Source {
        target: Target::Candidate,
        fence,
        source: bg.selected_source.clone().unwrap(),
    });
    assert!(bg.candidate.is_none());
    assert_eq!(bg.hue.turn, 14564);
}
#[test]
fn cancel_drops_pattern_only_and_use_requires_latest_candidate_hue() {
    let mut bg = ready();
    bg.generate(17);
    let candidate = bg.candidate.as_mut().unwrap();
    candidate.pair = Some(bg.selected.clone());
    candidate.source = bg.selected_source.clone();
    bg.phase = Phase::Ready;
    assert!(bg.can_use());
    bg.hue.turn = 27307;
    bg.hue.revision = 9;
    assert!(!bg.can_use());
    bg.discard();
    assert_eq!(bg.hue.turn, 27307);
    assert_eq!(bg.hue.revision, 9);
    assert!(bg.candidate.is_none());
    assert_eq!(bg.selection_revision, 0);
}
#[test]
fn accepted_commit_and_later_hue_survive_leaving_and_publication() {
    let mut bg = ready();
    bg.generate(17);
    let commit = Commit {
        operation: Uuid::new_v4(),
        expected_revision: 0,
        source: bg.selected_source.clone().unwrap(),
        pair: bg.selected.clone(),
    };
    bg.commit = Some(commit.clone());
    bg.phase = Phase::Applying;
    bg.hue.turn = 14564;
    bg.hue.revision = 2;
    bg.discard();
    assert!(bg.candidate.is_some());
    assert!(!bg.can_cancel());
    bg.event(Event::Published {
        scope: bg.scope,
        operation: commit.operation,
        outcome: Publication::Committed(commit.selection()),
    });
    assert_eq!(bg.selection_revision, 1);
    assert_eq!(bg.hue.turn, 14564);
    assert_eq!(bg.hue.revision, 2);
    assert!(bg.candidate.is_none());
}

#[test]
fn unknown_saved_material_is_display_only_even_with_valid_transport() {
    let mut bg = ready();
    let mut pair = (*bg.selected).clone();
    pair.material.algorithm = "historical-material-unknown".into();
    bg.selected = Arc::new(pair);
    assert!(!bg.editable());
    let hash = bg.selected.normal_sha256.clone();
    bg.generate(17);
    assert!(bg.candidate.is_none());
    assert_eq!(bg.selected.normal_sha256, hash);
}

#[tokio::test]
async fn production_reducer_rejects_color_actions_for_unknown_saved_material() {
    let mut state = State::new("http://127.0.0.1:9".into());
    state.domains.ui.state.view = ViewState::UserSettings;
    state.domains.settings.current_section =
        crate::domains::settings::state::SettingsSection::Theme;
    state.background = ready();
    let mut pair = (*state.background.selected).clone();
    pair.material.algorithm = "historical-material-unknown".into();
    state.background.selected = Arc::new(pair);
    let original = state.background.hue;
    let _ = update(&mut state, Message::OpenColor);
    let _ = update(&mut state, Message::SetHue(14564));
    let _ = update(&mut state, Message::Regenerate);
    assert!(!state.background.editor);
    assert_eq!(state.background.hue, original);
    assert!(state.background.candidate.is_none());
}

#[tokio::test]
async fn uncertain_retry_and_leave_preserve_original_operation_and_latest_hue()
{
    let mut state = State::new("http://127.0.0.1:9".into());
    state.domains.ui.state.view = ViewState::UserSettings;
    state.domains.settings.current_section =
        crate::domains::settings::state::SettingsSection::Theme;
    state.background = ready();
    let bg = &mut state.background;
    bg.generate(17);
    bg.candidate.as_mut().unwrap().source = bg.selected_source.clone();
    bg.candidate.as_mut().unwrap().pair = Some(bg.selected.clone());
    bg.phase = Phase::Ready;
    let _ = update(&mut state, Message::Use);
    let commit = state.background.commit.clone().unwrap();
    state.background.event(Event::Published {
        scope: state.background.scope,
        operation: commit.operation,
        outcome: Publication::Uncertain("sync failure".into()),
    });
    let original = state.background.selected.clone();
    let _ = update(&mut state, Message::SetHue(27307));
    let _ = update(&mut state, Message::Cancel);
    assert_eq!(state.background.phase, Phase::Uncertain);
    assert!(Arc::ptr_eq(&state.background.selected, &original));
    state.domains.ui.state.view = ViewState::Library;
    let scope = state.background.scope;
    let _ = update(&mut state, Message::Left(scope));
    assert_eq!(
        state.background.commit.as_ref().unwrap().operation,
        commit.operation
    );
    state.domains.ui.state.view = ViewState::UserSettings;
    let _ = update(&mut state, Message::Retry);
    assert_eq!(state.background.phase, Phase::Checking);
    let _ = update(&mut state, Message::Retry);
    assert_eq!(
        state.background.commit.as_ref().unwrap().operation,
        commit.operation
    );
    assert_eq!(
        state.background.commit.as_ref().unwrap().pair.material,
        commit.pair.material
    );
    assert_eq!(state.background.hue.turn, 27307);
    assert!(!state.background.can_cancel());
    state.background.event(Event::Published {
        scope: state.background.scope,
        operation: commit.operation,
        outcome: Publication::Committed(commit.selection()),
    });
    assert_eq!(state.background.phase, Phase::Idle);
    assert_eq!(state.background.hue.turn, 27307);
    assert!(state.background.commit.is_none());
}
