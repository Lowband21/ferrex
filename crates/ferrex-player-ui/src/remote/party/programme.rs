//! Reuse the ordinary browser as a picker, including its Home and channel
//! routes. Play and Add are explicit room operations, never solo takeovers.
use super::*;

fn offer(
    state: &mut State,
    choice: PartyChoice,
    title: String,
) -> Task<DomainMessage> {
    let task = open(state);
    state.remote.party.page = Page::Selection(PartyResult {
        choice,
        title: Text::new(title.chars().take(256).collect::<String>()).unwrap(),
    });
    state.remote.party.previous_page = None;
    state.remote.party.from_results = false;
    state.remote.party.return_focus = Some("party-add".into());
    task
}

pub(crate) fn offer_channel(
    state: &mut State,
    channel: Uuid,
    revision: u64,
    title: String,
) -> Task<DomainMessage> {
    offer(state, PartyChoice::Channel { channel, revision }, title)
}

pub(crate) fn offer_playback(
    state: &mut State,
    input: &PlaybackMessage,
) -> Option<Task<DomainMessage>> {
    if !invitation(state) {
        return None;
    }
    let id = match *input {
        PlaybackMessage::PlayMediaWithId(id)
        | PlaybackMessage::PlayMediaWithIdAt(id, _)
        | PlaybackMessage::PlayMediaWithIdFromStart(id)
        | PlaybackMessage::PlayMediaWithOptions { id, .. } => id,
        PlaybackMessage::PlaySeriesNextEpisode(series) => {
            let task = open(state);
            return Some(Task::batch([
                task,
                update(
                    state,
                    Input::Catalog(
                        PartyCatalog::Episodes { series: series.0 },
                        0,
                    ),
                ),
            ]));
        }
        _ => return None,
    };
    let target = match state.domains.ui.state.repo_accessor.get(&id) {
        Ok(Media::Movie(m)) => Some(PartyTarget {
            item: m.id.0,
            file: m.file.id,
            episode: false,
        }),
        Ok(Media::Episode(e)) => Some(PartyTarget {
            item: e.id.0,
            file: e.file.id,
            episode: true,
        }),
        _ => None,
    };
    let Some(target) = target else {
        let task = open(state);
        state.remote.party.page = Page::Find;
        state.remote.party.notice =
            Some("Find the title in the party to check access.");
        return Some(task);
    };
    let title = ordinary::catalog_title(state, id)
        .unwrap_or_else(|| "Selected title".into());
    Some(offer(state, PartyChoice::Item { target }, title))
}

pub(super) fn back(state: &mut State) -> bool {
    if current(state)
        .and_then(PartySnapshot::live)
        .is_some_and(|live| live.playlist.is_some())
        && matches!(state.remote.party.page, Page::Results)
    {
        state.remote.party.page = Page::People;
        state.remote.party.return_focus = Some("party-playlist".into());
        return true;
    }
    let party = &mut state.remote.party;
    let caller = match &party.page {
        Page::People => return false,
        Page::Queue => {
            party.page = Page::People;
            "party-queue"
        }
        Page::Selection(item) => {
            if matches!(item.choice, PartyChoice::Queued { .. }) {
                party.page = Page::Queue;
                return true;
            } else if party.from_results {
                party.page = Page::Results;
                return true;
            } else {
                party.page = Page::People;
                return false;
            }
        }
        Page::Results => {
            if !party.show_previous
                && let Some((_, index)) = &party.previous_page
            {
                // Restore the original private page and exact series row.
                party.return_focus =
                    Some(format!("party-result-{index}").into());
                party.show_previous = true;
                return true;
            }
            party.show_previous = false;
            party.previous_page = None;
            if party.channel_results {
                party.page = Page::Queue;
                "party-channels"
            } else {
                party.page = Page::Find;
                "party-search"
            }
        }
        Page::Find => {
            party.page = Page::Queue;
            "party-find"
        }
    };
    party.return_focus = Some(caller.into());
    true
}

pub(super) fn page(state: &State) -> Option<&PartyPage> {
    let party = &state.remote.party;
    if party.show_previous {
        party.previous_page.as_ref().map(|(p, _)| p)
    } else {
        view(state).page.as_ref()
    }
}

pub(super) fn update(state: &mut State, input: Input) -> Task<DomainMessage> {
    let Some(snapshot) = current(state) else {
        return Task::none();
    };
    let room = snapshot.room;
    let revision = snapshot.revision;
    let Some(p) = snapshot.programme.as_ref() else {
        return Task::none();
    };
    // A stale device or search action must never open an invitation
    // queue over a live channel.
    if let Some(live) = p.live {
        let (Some(music), Some(occurrence)) = (live.playlist, p.occurrence)
        else {
            return Task::none();
        };
        if view(state).reconnecting || state.remote.party.confirm.is_some() {
            return Task::none();
        }
        let expected = PartyCatalog::Playlist {
            channel: live.channel,
            occurrence,
        };
        match &input {
            Input::People => {}
            Input::Catalog(catalog, _) if catalog == &expected => {}
            Input::Select(result)
                if matches!(state.remote.party.page, Page::Results)
                    && !view(state).searching =>
            {
                let Some(index) = page(state)
                    .filter(|p| p.catalog == expected)
                    .and_then(|p| p.results.iter().position(|v| v == result))
                else {
                    return Task::none();
                };
                let PartyChoice::Queued { entry } = result.choice else {
                    return Task::none();
                };
                if music.entry == entry {
                    state.remote.party.notice =
                        Some("This track is playing now.");
                } else if !snapshot.can_control() {
                    state.remote.party.notice = Some(
                        "Only the first listener can change this playlist.",
                    );
                } else {
                    let question = format!(
                        "Play “{}” for everyone?",
                        result.title.as_str()
                    );
                    let request = PartyRequest::PlaylistPick {
                        room,
                        occurrence,
                        revision,
                        entry,
                    };
                    confirm(
                        state,
                        Confirm::Playlist {
                            id: Uuid::new_v4(),
                            question,
                            request,
                        },
                        format!("party-result-{index}"),
                    );
                }
                return Task::none();
            }
            _ => return Task::none(),
        }
    }
    let queue_revision = p.queue_revision;
    match input {
        Input::People => {
            state.remote.party.page = Page::People;
            state.remote.party.return_focus = Some("party-people".into());
        }
        Input::Queue => {
            state.remote.party.page = Page::Queue;
            state.remote.party.return_focus = Some("party-find".into());
        }
        Input::Find => {
            state.remote.party.page = Page::Find;
            state.remote.party.show_previous = false;
            state.remote.party.previous_page = None;
            let key = if state.interface_mode.is_tenfoot() {
                "party-letter-A"
            } else {
                "party-query"
            };
            state.remote.party.return_focus = Some(key.into());
            return focus(key);
        }
        Input::Query(text) => {
            state.remote.party.query = text.chars().take(128).collect()
        }
        Input::Letter(c) => {
            let query = &mut state.remote.party.query;
            if c == '\u{8}' {
                query.pop();
            } else if query.chars().count() < 128 {
                query.push(c);
            }
        }
        Input::Catalog(catalog, offset) => {
            if matches!(&catalog,PartyCatalog::Titles {query} if query.as_str().trim().is_empty())
            {
                state.remote.party.notice = Some("Enter a title to search.");
                return focus("party-query");
            }
            if view(state).searching
                || view(state).choosing
                || view(state).reconnecting
            {
                return Task::none();
            }
            let party = &mut state.remote.party;
            party.page = Page::Results;
            party.channel_results = matches!(catalog, PartyCatalog::Channels);
            if !matches!(catalog, PartyCatalog::Episodes { .. }) {
                party.previous_page = None;
            }
            party.show_previous = false;
            party.return_focus = Some("party-result-0".into());
            return request(
                state,
                PartyRequest::Find {
                    room,
                    catalog,
                    offset,
                },
            );
        }
        Input::Select(result) => {
            let queued = matches!(result.choice, PartyChoice::Queued { .. });
            if let PartyChoice::Series { series } = result.choice {
                state.remote.party.previous_page = page(state).and_then(|p| {
                    let index = p.results.iter().position(|v| v == &result)?;
                    Some((p.clone(), index))
                });
                return update(
                    state,
                    Input::Catalog(PartyCatalog::Episodes { series }, 0),
                );
            }
            let return_to = if let PartyChoice::Queued { entry } = result.choice
            {
                format!("party-entry-{entry}")
            } else {
                let index = page(state)
                    .and_then(|p| p.results.iter().position(|v| v == &result))
                    .unwrap_or_default();
                format!("party-result-{index}")
            };
            state.remote.party.return_focus = Some(return_to.into());
            state.remote.party.from_results = !queued;
            state.remote.party.page = Page::Selection(result);
        }
        Input::Choose(play) => {
            let Page::Selection(result) = &state.remote.party.page else {
                return Task::none();
            };
            if view(state).choosing
                || view(state).reconnecting
                || (play && !snapshot.host())
            {
                return Task::none();
            }
            let choice = result.choice.clone();
            return request(
                state,
                PartyRequest::Choose {
                    room,
                    revision,
                    choice,
                    play,
                },
            );
        }
        Input::Edit(entry, change) => {
            if !snapshot.host() || view(state).reconnecting {
                return Task::none();
            }
            state.remote.party.page = Page::Queue;
            if change == PartyEdit::Remove {
                state.remote.party.return_focus = Some("party-find".into());
            }
            return request(
                state,
                PartyRequest::Edit {
                    room,
                    queue_revision,
                    entry,
                    change,
                },
            );
        }
        _ => {}
    }
    Task::none()
}
