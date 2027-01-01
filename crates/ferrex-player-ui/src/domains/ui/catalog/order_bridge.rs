//! Queue crossings resolve the target on the current connection. The
//! library browser can move freely while its player has a detached cursor.
use super::super::playback_ui::orders::{self, Selection};
use super::*;
use ferrex_client_core::play_order::{self, Start};
use ferrex_core::api::types::catalog::{
    EntryStart, EpisodeBoundary, ItemId, ItemRef, MAX_QUEUE_ITEMS, OrderSource,
    PersonalPlaylist, PlayBlock, PlayBlockKind, PlayTarget, QueueRepeat,
};

// Leave only this seat. Keep the exact list visit and displayed occurrence
// through the server's leave acknowledgement, never a numeric list index.
pub(super) struct AfterStation {
    visit: Visit,
    output: Uuid,
    station: Uuid,
    started: Instant,
    id: ferrex_core::api::types::collections::CollectionId,
    entry: Uuid,
}

pub(crate) fn seat(state: &State, station: Uuid) -> Option<Uuid> {
    if !minimized(state)
        || !crate::remote::party::listening_here(state, station)
        || !state.catalog.output()?.playlist_output
    {
        return None;
    }
    Some(state.catalog.pending.as_ref()?.id)
}

pub(crate) fn on_my_own(
    state: &mut State,
    visit: Visit,
    output: Uuid,
    id: ferrex_core::api::types::collections::CollectionId,
    entry: Uuid,
) -> Task<DomainMessage> {
    let Some(station) = playlist_station(state, visit) else {
        return Task::none();
    };
    if state.catalog.after_station.is_some()
        || seat(state, station) != Some(output)
    {
        return Task::none();
    }
    state.catalog.after_station = Some(AfterStation {
        visit,
        output,
        station,
        id,
        entry,
        started: Instant::now(),
    });
    sequence::transport(state, Transport::Stop).task
}

pub(super) fn left_station(state: &mut State) -> Task<DomainMessage> {
    let Some(choice) = state.catalog.after_station.take() else {
        return Task::none();
    };
    if choice.started.elapsed() > Duration::from_secs(15)
        || playlist_station(state, choice.visit) != Some(choice.station)
        || state
            .catalog
            .pending
            .as_ref()
            .is_some_and(|p| p.id != choice.output)
        || state.ordinary_playback.starting()
        || state.catalog.downloads.reader.is_some()
        || crate::remote::party::active(state)
            && !crate::remote::party::listening_here(state, choice.station)
    {
        return Task::none();
    }
    if playback::can_start(state) {
        return Task::done(DomainMessage::Ui(orders::play_member(
            choice.id,
            choice.visit.1,
            choice.entry,
            orders::Place::Entire,
        )));
    }
    state.catalog.after_station = Some(choice);
    Task::none()
}

pub(crate) fn station_visit(token: Uuid, revision: u64) -> super::Visit {
    super::Visit(token, revision)
}

pub(crate) fn reference(target: &CatalogTarget) -> Option<ItemRef> {
    Some(ItemRef {
        library: LibraryId(target.library.parse().ok()?),
        item: ItemId(target.item.parse().ok()?),
    })
}

fn target(subject: ItemRef) -> CatalogTarget {
    CatalogTarget {
        library: subject.library.0.to_string(),
        item: subject.item.0.to_string(),
    }
}

pub(crate) fn presenting(state: &State, id: Uuid) -> bool {
    state.catalog.output().is_some_and(|s| {
        s.id == id
            && s.current(state)
            && (s.busy
                || s.sequence.next.is_some()
                || state.catalog.pending.is_some())
    })
}

pub(crate) fn related(
    state: &State,
    item: &str,
) -> Option<(Uuid, ItemRef, ItemRef, String, bool)> {
    let from = playing(state)?;
    let s = state.catalog.output()?;
    let detail = s.detail.as_ref()?;
    if s.busy
        || detail.summary.kind != "music.recording"
        || s.sequence.lineup.current()?.title.target != detail.summary.target
    {
        return None;
    }
    let cut = detail
        .media
        .as_ref()?
        .related
        .iter()
        .find(|e| e.item == item)?;
    let to = ItemRef {
        library: from.library,
        item: ItemId(item.parse().ok()?),
    };
    Some((s.id, from, to, cut.title.clone(), cut.same_timeline))
}

pub(crate) fn queue_visible(state: &State) -> bool {
    !minimized(state)
        && plays(state)
        && state.catalog.output().is_some_and(|s| {
            s.sequence.expanded
                && !s.sequence.settings
                && !s.playlist_output
                && s.current(state)
        })
}

pub(crate) fn playing(state: &State) -> Option<ItemRef> {
    if !plays(state) || state.catalog.downloads.reader.is_some() {
        return None;
    }
    let s = state.catalog.output()?;
    if s.playlist_output || !s.current(state) {
        return None;
    }
    reference(&s.detail.as_ref()?.summary.target)
}

pub(crate) fn selected_version(state: &State) -> Option<Uuid> {
    let s = state.catalog.output()?;
    let source = state.catalog.pending.as_ref()?.active.as_ref()?;
    let summary = source.plan.summary(&s.grant).ok()?;
    if reference(&summary.target)? != playing(state)? {
        return None;
    }
    summary
        .rendition
        .parse()
        .ok()
        .filter(|v: &Uuid| !v.is_nil())
}

pub(crate) fn allow_transfer(state: &mut State) -> bool {
    playback::disarm(state)
}

pub(crate) fn prior_sample(
    state: &mut State,
) -> Result<Option<Uuid>, Task<DomainMessage>> {
    playback::prior_sample(state)
}
pub(crate) fn uncertain(state: &State) -> bool {
    playback::uncertain(state)
}

pub(crate) fn revoke_output(state: &mut State) -> Task<DomainMessage> {
    playback::revoke(state)
}

pub(crate) fn idle(state: &State) -> bool {
    state.catalog.pending.is_none()
        && state.catalog.listening.is_none()
        && state.catalog.downloads.reader.is_none()
}

pub(crate) fn snapshot(state: &State) -> Option<orders::CatalogOrder> {
    let subject = playing(state)?;
    let s = state.catalog.output()?;
    let sequence = &s.sequence.lineup;
    let window = sequence.window(0, 0);
    let mut rows = Vec::with_capacity(window.total as usize);
    let mut offset = 0;
    while offset < window.total {
        let part = sequence.window(offset, 100);
        if part.rows.is_empty() {
            return None;
        }
        offset += part.rows.len() as u32;
        for row in part.rows {
            let id = reference(&row.title.target)?;
            rows.push((
                row.number,
                PlayTarget::catalog(id),
                row.title.title,
                sequence.playlist_member(row.number),
            ));
        }
    }
    let detail = s.detail.as_ref()?;
    if rows.is_empty() {
        rows.push((
            1,
            PlayTarget::catalog(subject),
            detail.summary.title.clone(),
            None,
        ));
    }
    let index = window.index as usize;
    if rows.get(index)?.1.reference != subject {
        return None;
    }
    rows[index].1.version = Some(selected_version(state)?);
    let repeat = match window.repeat {
        CatalogRepeat::One => QueueRepeat::One,
        CatalogRepeat::Off => QueueRepeat::Off,
        CatalogRepeat::All => QueueRepeat::All,
    };
    let original = sequence.initial_order();
    let source = sequence.order_source();
    let block = if source.is_none() {
        let source = s.sequence.parent;
        source.map(|(parent, kind)| PlayBlock {
            id: Uuid::new_v4(),
            parent,
            kind,
            following: s.sequence.next_season,
            stop: s.sequence.stop,
        })
    } else {
        None
    };
    Some(orders::CatalogOrder {
        key: s.id,
        rows,
        index,
        repeat,
        original,
        source,
        block,
    })
}

pub(crate) fn identity(
    state: &State,
) -> Option<(Uuid, u64, usize, bool, QueueRepeat)> {
    playing(state)?;
    let s = state.catalog.output()?;
    let page = s.sequence.lineup.window(0, 0);
    let repeat = match page.repeat {
        CatalogRepeat::One => QueueRepeat::One,
        CatalogRepeat::Off => QueueRepeat::Off,
        CatalogRepeat::All => QueueRepeat::All,
    };
    Some((
        s.id,
        page.current.unwrap_or(1),
        page.total as usize,
        page.shuffled,
        repeat,
    ))
}

pub(crate) fn clear_sleep(state: &mut State) {
    if let Some(s) = state.catalog.output_mut() {
        s.sequence.timer = false;
        s.sequence.lineup.set_sleep(None);
    }
}

pub(crate) fn sleep_after(state: &State) -> bool {
    state.catalog.output().is_some_and(|s| {
        s.sequence.lineup.window(0, 0).sleep_minutes == Some(0)
    })
}

pub(crate) type Active = dock::Continuation;

impl Active {
    pub(crate) fn title(&self) -> &str {
        &self.detail.summary.title
    }
}

pub(crate) async fn check_target(
    session: CatalogSession,
    connection: CatalogConnection,
    item: PlayTarget,
) -> bool {
    let subject = target(item.reference);
    let Ok(request) = session.detail(&subject) else {
        return false;
    };
    let Ok(reply) = connection.exchange(&request).await else {
        return false;
    };
    let CatalogData::Detail(detail) = reply.data else {
        return false;
    };
    let rendition = item.version.map(|v| v.to_string());
    detail.summary.available
        && detail.summary.target == subject
        && session.play(&detail, rendition.as_deref()).is_ok()
}

pub(crate) fn resolve(
    state: &State,
    start: Start,
    source: Option<OrderSource>,
) -> Option<Task<DomainMessage>> {
    let s = active(state)?;
    let session = s.session()?.clone();
    let connection = s.connection.clone();
    Some(Task::perform(
        open(
            session,
            connection,
            start,
            source,
            s.audio_kbps,
            s.sequence.spectrum,
            false,
        ),
        move |prepared| orders::prepared(start, prepared),
    ))
}

pub(super) async fn open(
    session: CatalogSession,
    connection: CatalogConnection,
    start: Start,
    source: Option<OrderSource>,
    rate: Option<u16>,
    spectrum: bool,
    recording_only: bool,
) -> Option<Arc<Active>> {
    let subject = target(start.entry.target.reference);
    let read = session.detail(&subject).ok()?;
    let CatalogData::Detail(detail) =
        connection.exchange(&read).await.ok()?.data
    else {
        return None;
    };
    if !detail.summary.available || detail.summary.target != subject {
        return None;
    }
    let rendition = start.entry.target.version.map(|v| v.to_string());
    if recording_only
        && (detail.summary.kind != "music.recording"
            || detail.media.as_ref().is_none_or(|notes| notes.video))
    {
        return None;
    }
    let request = if rendition.is_some() {
        session.play(&detail, rendition.as_deref()).ok()?
    } else {
        Surface::play_call(&session, &detail, spectrum)?
    };
    // Only a member originating in the saved lineup may request its
    // station ticket. Inserts, including a song from another library,
    // keep the queue’s history mode and use normal item authorization.
    let publication = source
        .filter(|_| start.entry.source_entry.is_some())
        .and_then(|s| {
            s.station.map(|station| PersonalPlaylist {
                station,
                record_listens: s.record_history,
            })
        });
    let call = if detail.summary.kind == "music.recording" {
        request.for_playlist(publication).ok()?
    } else {
        request
    };
    let CatalogData::Opened(mut plan) =
        connection.exchange(&call).await.ok()?.data
    else {
        return None;
    };
    let grant = connection.grant().ok()?;
    if let Some(id) = start.entry.target.version
        && plan.summary(&grant).ok()?.rendition.parse::<Uuid>().ok() != Some(id)
    {
        return None;
    }
    let video = plan.playback(&grant).ok()?.video;
    if recording_only && video {
        return None;
    }
    if !video && let Some(rate) = rate {
        plan = plan.listening_at(&grant, rate).ok()?;
    }
    let prepared = playback::prepare(connection, plan).await?;
    Some(Arc::new(Active { detail, prepared }))
}

pub(crate) fn start(
    state: &mut State,
    start: Start,
    opened: &Active,
) -> Option<Task<DomainMessage>> {
    if !idle(state) || !playback::available(state) || !opened.prepared.fresh() {
        return None;
    }
    let s = active(state)?;
    let subject = &opened.detail.summary.target;
    if reference(subject)? != start.entry.target.reference {
        return None;
    }
    let mut surface = Surface::new(
        s.authority.clone(),
        s.connection.clone(),
        s.grant.clone(),
    );
    surface.session = Some(s.session()?.clone());
    surface.folders = vec![
        s.folders
            .iter()
            .find(|f| f.id == subject.library && f.enabled)?
            .clone(),
    ];
    surface.audio_kbps = s.audio_kbps;
    surface.controls.resume_queue = false;
    surface.sequence.gain = s.sequence.gain;
    surface.sequence.spectrum = s.sequence.spectrum;
    if (!opened.prepared.playback.video
        || opened.detail.summary.kind == "music.recording")
        && !surface
            .sequence
            .lineup
            .insert(vec![opened.detail.summary.clone()], false)
    {
        return None;
    }
    surface.detail = Some(opened.detail.clone());
    surface.replay = true;
    surface.sequence.seek = Some(start.cursor.position_ms);
    for route in [
        CatalogRoute::Titles {
            library: subject.library.clone(),
        },
        CatalogRoute::Detail {
            library: subject.library.clone(),
            item: subject.item.clone(),
        },
    ] {
        surface.nav.push(surface.nav.visit().serial, route)?;
    }
    state.catalog.listening = Some(surface);
    state.catalog.docked = !opened.prepared.playback.video;
    let result = playback::start(state, Some(opened.prepared.clone()));
    if state.orders.independent()
        && let Some(session) = &mut state.catalog.pending
    {
        session.independent = true;
    }
    if state.catalog.pending.is_none() {
        state.catalog.listening = None;
        state.catalog.docked = false;
        return None;
    }
    Some(result.task)
}

pub(crate) fn select(
    state: &State,
    item: ItemRef,
    place: orders::Place,
    ticket: Uuid,
) -> Option<Task<DomainMessage>> {
    let s = active(state)?;
    let session = s.session()?.clone();
    let connection = s.connection.clone();
    let selected = target(item);
    if !(place == orders::Place::Next && orders::on_programme(state))
        && state.domains.settings.playback.auto_play_next
        && let Some(direct) =
            sequence::episode::Direct::from_detail(s, &selected)
    {
        return Some(Task::perform(direct.selection(), move |items| {
            orders::selected(ticket, place, items)
        }));
    }
    let scheme = s
        .detail
        .as_ref()
        .filter(|d| d.summary.target == selected)
        .and_then(|d| sequence::displayed(s, d).map(|(scheme, _)| scheme));
    Some(Task::perform(
        expand(session, connection, item, scheme, None),
        move |items| orders::selected(ticket, place, items),
    ))
}

pub(crate) async fn expand(
    session: CatalogSession,
    connection: CatalogConnection,
    item: ItemRef,
    scheme: Option<&'static str>,
    begin: Option<ItemRef>,
) -> Option<Selection> {
    let subject = target(item);
    let call = session.detail(&subject).ok()?;
    let CatalogData::Detail(detail) =
        connection.exchange(&call).await.ok()?.data
    else {
        return None;
    };
    if detail.summary.target != subject || !detail.summary.available {
        return None;
    }
    if !matches!(
        detail.summary.kind.as_str(),
        "music.release" | "music.artist" | "tv.season" | "tv.series"
    ) {
        let mut single = Selection::single(
            PlayTarget::catalog(item),
            detail.summary.title.clone(),
        );
        let selected = detail.preferred_playback()?;
        single.entries[0].target.version =
            Some(selected.rendition.parse().ok()?);
        if !matches!(detail.summary.kind.as_str(), "music.recording")
            && let Some(ms) = detail
                .media
                .as_ref()
                .and_then(|m| m.viewer.as_ref())
                .filter(|facts| !facts.finished)
                .and_then(|facts| facts.position_ms)
                .filter(|&ms| ms > 0)
        {
            single.entries[0].start = EntryStart::Resume(ms);
        }
        return Some(single);
    }
    let scheme = scheme
        .or_else(|| sequence::preferred(&detail).map(|(scheme, _)| scheme))?;
    let mut cursor = Some(session.children(&subject, scheme.to_string()).ok()?);
    let mut entries = vec![];
    let mut titles = vec![];
    let mut revision = None;
    let mut block = PlayBlock {
        id: Uuid::new_v4(),
        parent: item,
        following: None,
        stop: None,
        kind: match detail.summary.kind.as_str() {
            "music.release" | "music.artist" => PlayBlockKind::Album,
            _ if scheme == "story" => PlayBlockKind::Story,
            _ => PlayBlockKind::Season,
        },
    };
    let mut first_season = None;
    let mut found = begin.is_none();
    'pages: while let Some(page) = cursor.take() {
        let result = connection.exchange(&page).await.ok()?;
        let CatalogData::Children(children) = result.data else {
            return None;
        };
        if children.parent != subject
            || children.scheme != scheme
            || revision
                .replace(children.revision)
                .is_some_and(|v| v != children.revision)
        {
            return None;
        }
        let rows = children.page?.titles;
        if rows.is_empty() && result.next.is_some() {
            return None;
        }
        for (index, row) in rows.into_iter().enumerate() {
            if !found {
                if reference(&row.target) != begin {
                    continue;
                }
                found = true;
            }
            if block.kind != PlayBlockKind::Album
                && !entries.is_empty()
                && (!row.available || row.gap_from.is_some())
            {
                block.stop = Some(if !row.available {
                    EpisodeBoundary::Unavailable
                } else {
                    EpisodeBoundary::NumberingGap
                });
                break 'pages;
            }
            if entries.len() >= MAX_QUEUE_ITEMS || !row.available {
                return None;
            }
            if let Some(season) =
                children.cards.get(index).and_then(|c| c.season)
            {
                if first_season.is_some_and(|old| old != season) {
                    // A selected story may include a film, whose card has no
                    // season. Only the next numbered episode ends the block.
                    block.following = Some(reference(&row.target)?);
                    break 'pages;
                }
                first_season = Some(season);
            }
            let mut entry = play_order::entry(
                PlayTarget::catalog(reference(&row.target)?),
                EntryStart::Beginning,
            );
            entry.block = Some(block.id);
            entries.push(entry);
            titles.push(row.title);
        }
        cursor = result.next;
    }
    (!entries.is_empty()).then_some(Selection {
        entries,
        titles,
        blocks: vec![block],
        source: None,
    })
}

pub(crate) fn session_pair(
    state: &State,
) -> Option<(CatalogSession, CatalogConnection)> {
    let s = active(state)?;
    Some((s.session()?.clone(), s.connection.clone()))
}

pub(crate) fn downloaded(state: &State) -> bool {
    state.catalog.downloads.reader.is_some()
}

/// Re-read only the selection about to replace another session. Do not
/// open its stream or alter the page until the user has confirmed.
pub(crate) fn check_browser(
    state: &State,
    message: &Message,
) -> Option<impl Future<Output = bool> + Send + use<>> {
    let (session, connection) = session_pair(state)?;
    let mut window = None;
    let mut playlist_entry = None;
    let mut focus = None;
    let selected = match message {
        Message::Feed(id, feed::Event::Play(row, slot)) => {
            let (current, rows) = feed::current(state)?;
            if current != *id {
                return None;
            }
            Some(rows.get(*row)?.titles.get(*slot)?.target.clone())
        }
        Message::Click(visit, action) => {
            let s = active(state)?;
            if s.token() != *visit || s.busy {
                return None;
            }
            match action {
                Action::Play(_) => {
                    Some(s.detail.as_ref()?.summary.target.clone())
                }
                Action::PlayTitle(item) | Action::ResumeTitle(item) => {
                    let title = s
                        .page_with(item)?
                        .titles
                        .iter()
                        .find(|row| row.target.item == *item)?;
                    Some(title.target.clone())
                }
                Action::Inline(view::detail::Input::Play(at, item)) => {
                    let row = s.inline.track(*at)?;
                    if &row.target.item != item {
                        return None;
                    }
                    Some(row.target.clone())
                }
                Action::PlayOrder(scheme) | Action::ShuffleOrder(scheme) => {
                    let parent = &s.detail.as_ref()?.summary.target;
                    window = Some(if *scheme == "radio" {
                        session
                            .browse(&parent.library, "radio", &parent.item)
                            .ok()?
                    } else {
                        session.children(parent, (*scheme).to_string()).ok()?
                    });
                    None
                }
                Action::PlaySuggested => {
                    let d = s.detail.as_ref()?;
                    window = Some(session.episode_window(d).ok()?);
                    focus = Some(sequence::Focus::Episode(
                        d.overview.as_ref()?.following.clone()?,
                    ));
                    None
                }
                Action::ResumeAlbum => {
                    let d = s.detail.as_ref()?;
                    window = Some(session.album_window(d).ok()?);
                    focus = Some(sequence::Focus::Recording(
                        d.overview.as_ref()?.listening.clone()?,
                    ));
                    None
                }
                Action::Lists(choice) => {
                    let index = match choice {
                        ListInput::Play(index) => *index,
                        ListInput::Solo => Some(s.lists.picked?),
                        ListInput::SoloFromStart => None,
                        _ => return None,
                    };
                    if let Some(i) = index {
                        playlist_entry = Some(
                            s.lists.page.as_ref()?.entries.get(i)?.id.clone(),
                        );
                    }
                    let list = s.lists.selected.clone()?;
                    window = Some(
                        session
                            .playlists(
                                &s.selected()?.id,
                                CatalogListAction::Read { list },
                            )
                            .ok()?,
                    );
                    None
                }
                _ => return None,
            }
        }
        _ => return None,
    };
    Some(async move {
        let mut checked = selected;
        while let Some(call) = window.take() {
            let Ok(answer) = connection.exchange(&call).await else {
                return false;
            };
            let titles = match answer.data {
                CatalogData::Page(page) if focus.is_none() => page.titles,
                CatalogData::Playlists(page) => {
                    if let Some(entry) = &playlist_entry {
                        if let Some(e) =
                            page.entries.iter().find(|row| &row.id == entry)
                        {
                            if !e.title.available {
                                return false;
                            }
                            checked = Some(e.title.target.clone());
                            break;
                        }
                        window = answer.next;
                        continue;
                    }
                    page.entries.into_iter().map(|row| row.title).collect()
                }
                CatalogData::Children(rows) => {
                    if let Some(at) = &focus
                        && !at.matches(&rows)
                    {
                        return false;
                    }
                    let Some(page) = rows.page else { return false };
                    page.titles
                }
                _ => return false,
            };
            if let Some(first) = titles.first()
                && let Some(sequence::Focus::Episode(e)) = &focus
                && let Some(cut) = e.resume_cut
            {
                checked = Some(CatalogTarget {
                    library: first.target.library.clone(),
                    item: cut.0.to_string(),
                });
                break;
            }
            if let Some(row) =
                titles.iter().enumerate().find(|(_, r)| r.available)
            {
                if focus.is_some() && row.0 != 0 {
                    return false;
                }
                checked = Some(row.1.target.clone());
                break;
            }
            if focus.is_some() || titles.is_empty() {
                return false;
            }
            window = answer.next;
        }
        let Some(subject) = checked.as_ref().and_then(reference) else {
            return false;
        };
        check_target(session, connection, PlayTarget::catalog(subject)).await
    })
}

pub(crate) fn check_download(
    state: &State,
    message: &Message,
) -> Option<impl Future<Output = bool> + Send + use<>> {
    let Message::Device(stamp, event) = message else {
        return None;
    };
    downloads::check_saved(state, *stamp, event)
}

pub(crate) fn launch_title(state: &State, message: &Message) -> Option<String> {
    if let Message::Device(stamp, event) = message {
        return downloads::open_title(state, *stamp, event)
            .map(|name| format!("“{name}” from Downloads"));
    }
    if let Message::Feed(id, feed::Event::Play(row, slot)) = message {
        let (current, shelves) = feed::current(state)?;
        if *id != current {
            return None;
        }
        let value = shelves.get(*row)?.titles.get(*slot)?;
        return value.available.then(|| format!("“{}”", value.title));
    }
    let Message::Click(token, action) = message else {
        return None;
    };
    let s = active(state)?;
    if s.token() != *token || s.busy || !visible(state) {
        return None;
    }
    let title = match action {
        Action::Play(_)
        | Action::PlayOrder(_)
        | Action::ShuffleOrder(_)
        | Action::PlaySuggested
        | Action::ResumeAlbum => {
            format!("“{}”", s.detail.as_ref()?.summary.title)
        }
        Action::PlayTitle(item) | Action::ResumeTitle(item) => {
            let row = s
                .page_with(item)?
                .titles
                .iter()
                .find(|row| row.target.item == *item && row.available)?;
            format!("“{}”", row.title)
        }
        Action::Inline(view::detail::Input::Play(index, item)) => {
            let row = s.inline.track(*index)?;
            if row.target.item != *item || !row.available {
                return None;
            }
            format!("“{}”", row.title)
        }
        Action::ResumeQueue => "the saved listening queue".into(),
        // Picking a song in a shared list opens Join / Play on my own.
        // The choice alone must not displace the current playback.
        Action::Lists(ListInput::Play(Some(_)))
            if s.lists
                .selected
                .as_ref()
                .is_some_and(|p| p.supports_group()) =>
        {
            return None;
        }
        Action::Lists(
            ListInput::Play(_) | ListInput::Solo | ListInput::SoloFromStart,
        ) => "the selected playlist".into(),
        _ => return None,
    };
    Some(title)
}

pub(super) fn source_block(s: &Surface) -> Option<(ItemRef, PlayBlockKind)> {
    if s.lists.visible {
        return None;
    }
    let detail = s.detail.as_ref()?;
    let kind = match detail.summary.kind.as_str() {
        "music.release" | "music.artist" => PlayBlockKind::Album,
        "tv.series" | "tv.season"
            if sequence::displayed(s, detail)?.0 == "story" =>
        {
            PlayBlockKind::Story
        }
        "tv.series" | "tv.season" => PlayBlockKind::Season,
        _ => return None,
    };
    Some((reference(&detail.summary.target)?, kind))
}

/// Bind the chooser to a qualified title on the surface that opened it.
/// The chosen library may contain a different copy of an album or song.
pub(crate) fn save_subject(
    state: &State,
    item: ItemRef,
) -> Option<&CatalogTitle> {
    let s = active(state).filter(|s| s.current(state) && visible(state))?;
    let title = s
        .detail
        .iter()
        .map(|v| &v.summary)
        .chain((0..).map_while(|i| s.inline.track(i)))
        .chain(s.page.iter().flat_map(|p| p.titles.iter()))
        .find(|title| reference(&title.target) == Some(item))?;
    Some(title)
}

pub(crate) fn saving_detail(state: &State, item: ItemRef) -> Option<Visit> {
    let surface =
        active(state).filter(|s| s.current(state) && visible(state))?;
    let selected = &surface.detail.as_ref()?.summary.target;
    (reference(selected) == Some(item)).then(|| surface.token())
}
