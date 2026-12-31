//! Only the verified playing surface may describe a local recording.
//! Keep the browsing cursor and server delivery details out of MPRIS.
use super::*;

#[derive(Default)]
pub(crate) struct Current<'a> {
    pub id: Option<Uuid>,
    pub title: Option<&'a str>,
    pub steps: Option<(bool, bool)>,
}

pub(crate) fn saved(state: &State) -> bool {
    state.catalog.downloads.reader.is_some()
}

pub(crate) fn current(state: &State) -> Option<Current<'_>> {
    if !plays(state) {
        return Some(Current::default());
    }
    if state.catalog.downloads.reader.is_some() {
        let (id, previous, next) = downloads::local_media_keys(state)?;
        return Some(Current {
            id: Some(id),
            steps: Some((previous, next)),
            title: None,
        });
    }
    let s = state.catalog.output()?;
    if !s.current(state) || s.playlist_output {
        return None;
    }
    let item = remote_item(state)?;
    let title = if s
        .selected()
        .is_some_and(|f| !f.is_private && f.family != "personal_videos")
    {
        s.detail.as_ref().map(|d| d.summary.title.as_str())
    } else {
        None
    };
    let page = s.sequence.lineup.window(0, 0);
    let wrap = page.total > 0 && page.repeat == CatalogRepeat::All;
    Some(Current {
        id: Some(item.id),
        title,
        steps: Some((
            page.index > 0 || wrap,
            page.index + 1 < page.total || wrap,
        )),
    })
}

pub(crate) fn step(state: &State, previous: bool) -> Option<DomainMessage> {
    if !plays(state) {
        return None;
    }
    if state.catalog.downloads.reader.is_some() {
        return downloads::local_step(state, previous);
    }
    let s = state.catalog.output()?;
    Some(msg(Message::Transport(
        s.token(),
        Transport::Step(previous),
    )))
}
