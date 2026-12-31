//! A choice is per server account on this device. A track without a lyric
//! sheet falls back to Up Next without overwriting the chosen panel.
use super::*;
use crate::domains::ui::views::library_surface;

fn profile(state: &State) -> Option<String> {
    let access = state.content_access.as_ref()?;
    Some(format!("{}:{}", access.server_id, access.account_id))
}

pub(in super::super) fn preferred(state: &State) -> Option<ListeningPanel> {
    if state.interface_mode.is_tenfoot() {
        return None;
    }
    Some(
        profile(state)
            .map(|key| for_profile(state, &key))
            .unwrap_or_default(),
    )
}

pub(in super::super) fn for_profile(
    state: &State,
    key: &str,
) -> ListeningPanel {
    library_surface::retained(state)
        .preferences
        .listening
        .get(key)
        .copied()
        .unwrap_or_default()
}

pub(in super::super) fn remember(
    state: &mut State,
    key: String,
    choice: ListeningPanel,
) -> Task<DomainMessage> {
    let prefs = &mut library_surface::retained_mut(state).preferences.listening;
    if prefs.insert(key, choice) == Some(choice) {
        return Task::none();
    }
    library_surface::save_preferences(state)
}

fn usable(
    choice: ListeningPanel,
    lyrics: bool,
    visualization: bool,
) -> ListeningPanel {
    match choice {
        ListeningPanel::Lyrics if !lyrics => ListeningPanel::UpNext,
        ListeningPanel::Visualizer if !visualization => ListeningPanel::UpNext,
        choice => choice,
    }
}

pub(in super::super) fn present(s: &mut Surface, panel: ListeningPanel) {
    let Some(detail) = &s.detail else { return };
    if detail.summary.kind != "music.recording" {
        return;
    }
    let Some(notes) = detail.media.as_ref().filter(|m| !m.video) else {
        return;
    };
    let p = &mut s.sequence;
    let choice = usable(panel, notes.lyrics.is_some(), true);
    p.show_lyrics = choice == ListeningPanel::Lyrics;
    p.visualizing = choice == ListeningPanel::Visualizer;
    p.expanded = choice == ListeningPanel::UpNext
        && !s.playlist_output
        && p.lineup.current().is_some();
    if p.expanded {
        p.lineup.browse_queue(None);
    }
}

pub(super) fn choose(
    state: &mut State,
    choice: ListeningPanel,
) -> DomainUpdateResult {
    if state.interface_mode.is_tenfoot() {
        return none();
    }
    let Some(s) = state.catalog.output_mut() else {
        return none();
    };
    let Some(detail) = s.detail.as_ref() else {
        return none();
    };
    if detail.summary.kind != "music.recording"
        || detail.media.as_ref().is_none_or(|n| {
            n.video || choice != usable(choice, n.lyrics.is_some(), true)
        })
    {
        return none();
    }
    s.sequence.settings = false;
    s.sequence.alternatives = false;
    present(s, choice);
    let reveal = if s.sequence.expanded {
        desktop::reveal(state)
    } else {
        Task::none()
    };
    let Some(key) = profile(state) else {
        return done(reveal);
    };
    done(Task::batch([reveal, remember(state, key, choice)]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_panel_does_not_change_the_next_tracks_choice() {
        use ListeningPanel::*;
        assert_eq!(usable(Artwork, false, false), Artwork);
        for choice in [Lyrics, Visualizer, UpNext] {
            assert_eq!(usable(choice, false, false), UpNext);
            assert_eq!(usable(choice, true, true), choice);
        }
        assert_eq!(usable(Lyrics, true, false), Lyrics);
        assert_eq!(usable(Visualizer, false, true), Visualizer);
    }
}
