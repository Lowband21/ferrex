//! Personal storage belongs to the remembered login, separate from the
//! currently selected library. It grants no online or remote authority.
use super::*;
use ferrex_player_auth::manager::SavedLibrary;
use ferrex_presentation::connection_lifecycle::{ConnectionState, OutageCause};
use offline::CatalogDownloadEntry as Entry;
use transfer::{Network, Transfer, access};

mod listening;
#[cfg(all(feature = "desktop-integration", target_os = "linux"))]
pub(super) use listening::{local_media_keys, local_step};
mod panel;
mod shelf;
pub(crate) use listening::strip as listening_bar;
pub(super) use listening::{analysis_id, profile, unsupported};
pub(crate) mod collection;
mod reader;
mod transfer;

pub(crate) use panel::{offline_player, outage_button, overlay, panel};
pub(super) fn observe(
    state: &mut State,
    message: &crate::domains::player::messages::PlayerMessage,
) {
    reader::observe(state, message);
}

#[derive(Default)]
pub(super) struct Device {
    stamp: Uuid,
    account: Option<(String, Uuid)>,
    store: Option<Arc<SavedLibrary>>,
    opening: bool,
    busy: bool,
    pub(super) shown: bool,
    page: u32,
    more: bool,
    rows: Vec<Entry>,
    shelf: shelf::Shelf,
    reserved_bytes: u64,
    limit_gib: u16,
    limits_gib: Vec<u16>,
    lists: Vec<offline::CatalogLocalList>,
    list: Option<String>,
    order: Option<listening::Order>,
    notice: Option<&'static str>,
    saving: Option<Arc<Transfer>>,
    pub(super) reader: Option<reader::Reader>,
    synced: Option<(Uuid, u8)>,
    sync: Option<Uuid>,
}

impl Drop for Device {
    fn drop(&mut self) {
        if let Some(job) = self.saving.take() {
            job.cancel();
        }
    }
}

#[derive(Clone)]
pub enum Event {
    Listen(Uuid, listening::Control),
    Shelf(shelf::Control),
    QueueLabels(Uuid, Uuid, Arc<Vec<Option<(String, i64)>>>),
    Lyrics(u64, u32, LyricAction),
    Toggle,
    Page(u32),
    Limit(u16),
    LimitSaved(bool),
    Cancel,
    Open(u32, String, Option<String>),
    List(Option<String>),
    Forget(String),
    Ordered(Option<Arc<offline::CatalogLocalOrder>>),
    Remove(String),
    Renew(String),
    Retry,
    Dismiss,
    Restored(Option<Arc<SavedLibrary>>),
    Synced(Uuid, bool),
    PageReady(u32, Option<Arc<offline::CatalogLocalPage>>),
    Done(Option<Arc<SavedLibrary>>, bool),
    Removed(bool),
    Ready(Option<Arc<reader::Prepared>>),
    Written(Uuid, bool, bool),
}

/// Saved list positions are absolute. Never reinterpret a stale slot on
/// a different page, even when the same recording occurs there.
fn visible_slot(page: u32, at: u32) -> Option<usize> {
    let n = at.checked_sub(page.checked_mul(50)?)?;
    (n < 50).then_some(n as usize)
}

impl Device {
    fn selected_copy(
        &self,
        at: u32,
        key: &str,
        list: Option<&str>,
    ) -> Option<&Entry> {
        if self.list.as_deref() != list || self.busy || self.saving.is_some() {
            return None;
        }
        let row = self.rows.get(visible_slot(self.page, at)?)?;
        (row.key == key
            && row.received == row.byte_len
            && row.received > 0
            && row.expires_ms > chrono::Utc::now().timestamp_millis())
        .then_some(row)
    }
}

pub(in crate::domains::ui) fn switch_unavailable(state: &mut State) {
    if state.catalog.downloads.matches(state) {
        state.catalog.downloads.notice = Some(
            "Check the saved copy before switching. Playback hasn’t changed.",
        );
        state.catalog.downloads.shown = true;
    }
}

pub(super) fn open_title(
    state: &State,
    stamp: Uuid,
    event: &Event,
) -> Option<String> {
    let Event::Open(at, key, list) = event else {
        return None;
    };
    let d = &state.catalog.downloads;
    if d.stamp != stamp || !d.matches(state) {
        return None;
    }
    Some(
        d.selected_copy(*at, key, list.as_deref())?
            .title
            .title
            .clone(),
    )
}

/// Check a fresh snapshot of the exact selected occurrence, including its
/// on-disk length and local grant, without opening a decoder or a server URL.
pub(super) fn check_saved(
    state: &State,
    stamp: Uuid,
    event: &Event,
) -> Option<impl std::future::Future<Output = bool> + Send + use<>> {
    open_title(state, stamp, event)?;
    let Event::Open(at, key, list) = event else {
        return None;
    };
    let store = state.catalog.downloads.store.clone()?;
    let (at, key, list) = (*at, key.clone(), list.clone());
    Some(async move {
        access(&store, move |s| {
            let order = s.order(list.as_deref(), at, &key)?;
            let Some(step) = order.steps.get(order.index as usize) else {
                return Ok(false);
            };
            if step.slot != at || step.key != key {
                return Ok(false);
            }
            let (_, expiry) = s.step_label(step)?;
            Ok(expiry > chrono::Utc::now().timestamp_millis())
        })
        .await
            == Some(true)
    })
}

#[cfg(test)]
#[test]
fn saved_switch_checks_page_before_using_local_row() {
    assert_eq!(visible_slot(0, 49), Some(49));
    assert_eq!(visible_slot(1, 50), Some(0));
    assert_eq!(visible_slot(1, 99), Some(49));
    assert_eq!(visible_slot(1, 49), None);
    assert_eq!(visible_slot(1, 100), None);
    assert_eq!(visible_slot(u32::MAX, 0), None);
}

impl std::fmt::Debug for Event {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DownloadEvent")
    }
}

fn event(stamp: Uuid, event: Event) -> DomainMessage {
    msg(Message::Device(stamp, event))
}

fn account(state: &State) -> Option<Uuid> {
    if state.endpoint.draining() {
        return None;
    }
    let host = &state.connection;
    match host.state()? {
        ConnectionState::Ready { .. } => {
            host.identity.as_ref().map(|(u, _, _)| u.id)
        }
        ConnectionState::Unavailable {
            cause: OutageCause::Unreachable | OutageCause::AccessLapsed,
            ..
        } => host
            .identity
            .as_ref()
            .map(|(u, _, _)| u.id)
            .or_else(|| host.stored.as_ref().map(|a| a.user.id)),
        _ => None,
    }
}

fn network(state: &State) -> Option<Network> {
    let s = state
        .catalog
        .surface
        .as_ref()
        .filter(|s| s.current(state))?;
    Some(Network {
        connection: s.connection.clone(),
        directory: s.session.clone()?,
        grant: s.grant.clone(),
    })
}

impl Device {
    pub(super) fn present(&self) -> bool {
        self.shown
            || self.notice.is_some()
            || self.saving.is_some()
            || !self.rows.is_empty()
            || !self.limits_gib.is_empty()
    }
    pub(super) fn timed_lyrics(&self) -> bool {
        self.reader.as_ref().is_some_and(|r| {
            let copy = &r.input.item;
            !copy.playback.video
                && r.input.valid()
                && r.page.timed()
                && copy.media.as_ref().is_some_and(|m| r.lyrics.timed(m))
        })
    }

    pub(super) fn ticking(&self) -> bool {
        self.reader.is_some() || self.shown || self.saving.is_some()
    }
    fn matches(&self, state: &State) -> bool {
        self.account.as_ref().is_some_and(|(url, user)| {
            *url == state.server_url && Some(*user) == account(state)
        })
    }
}

pub(super) fn synchronize(state: &mut State) -> Task<DomainMessage> {
    let user = account(state);
    let mut tasks = vec![];
    let expired = state
        .catalog
        .downloads
        .store
        .as_ref()
        .is_some_and(|s| !s.current());
    if state.catalog.downloads.account.is_some()
        && (!state.catalog.downloads.matches(state) || expired)
    {
        tasks.push(reader::revoke(state));
        state.catalog.downloads = Device::default();
    }
    if let Some(user) = user {
        let surface = state
            .catalog
            .surface
            .as_ref()
            .filter(|s| s.session.is_some() && s.current(state));
        let d = &mut state.catalog.downloads;
        if d.account.is_none() {
            d.account = Some((state.server_url.clone(), user));
            d.stamp = Uuid::new_v4();
            d.opening = true;
            let auth = state.domains.auth.state.auth_service.clone();
            let stamp = d.stamp;
            tasks.push(Task::perform(async move{auth.saved_library(user,None).await.ok().flatten()},
                move|result|event(stamp,Event::Restored(result))));
        }
        if let Some(s) = surface {
            let next = (s.id, s.controls.offline_days);
            if let Some(store) = d.store.clone()
                && d.synced != Some(next)
                && d.sync.is_none()
                && d.saving.is_none()
                && let Some(directory) = s.session.clone()
            {
                d.synced = Some(next);
                let stamp = d.stamp;
                let token = Uuid::new_v4();
                d.sync = Some(token);
                let net = Network {
                    connection: s.connection.clone(),
                    directory,
                    grant: s.grant.clone(),
                };
                tasks.push(Task::perform(
                    async move { net.sync(&store).await.is_some() },
                    move |ok| event(stamp, Event::Synced(token, ok)),
                ));
            }
        } else {
            d.synced = None;
        }
        tasks.push(reader::sync(state));
    }
    Task::batch(tasks)
}

fn refresh(state: &mut State) -> Task<DomainMessage> {
    let d = &mut state.catalog.downloads;
    let Some(store) = d.store.clone() else {
        return Task::none();
    };
    let (stamp, page) = (d.stamp, d.page);
    d.shelf.close();
    d.busy = true;
    let selected = d.list.clone();
    Task::perform(
        async move {
            access(&store, move |s| s.page(selected.as_deref(), page * 50, 51))
                .await
                .map(Arc::new)
        },
        move |entries| event(stamp, Event::PageReady(page, entries)),
    )
}

enum Selection {
    Title(CatalogTitle, bool),
    List(CatalogPlaylist),
    Order(Box<collection::Snapshot>),
}

pub(super) fn download(state: &mut State) -> Task<DomainMessage> {
    let Some(s) = state.catalog.surface.as_ref().filter(|s| {
        s.current(state) && (s.is_collection() || s.video_profile())
    }) else {
        return Task::none();
    };
    if s.lists.visible {
        let Some(list) = s.lists.selected.clone() else {
            return Task::none();
        };
        return begin(state, Selection::List(list), s.audio_kbps);
    }
    let Some(detail) = s.detail.as_ref() else {
        return Task::none();
    };
    let album = detail.orderings.iter().any(|o| o == "album");
    begin(
        state,
        Selection::Title(detail.summary.clone(), album),
        s.audio_kbps,
    )
}

fn begin(
    state: &mut State,
    selection: Selection,
    kbps: Option<u16>,
) -> Task<DomainMessage> {
    let Some(net) = network(state) else {
        return Task::none();
    };
    let Some(account) = account(state) else {
        return Task::none();
    };
    let Ok(server) = Uuid::parse_str(&net.grant.server_id) else {
        return Task::none();
    };
    let device = &mut state.catalog.downloads;
    if device.saving.is_some()
        || device.opening
        || device.reader.is_some()
        || !net
            .directory
            .controls(&net.grant)
            .is_ok_and(|v| v.offline_days > 0)
    {
        return Task::none();
    }
    let auth = state.domains.auth.state.auth_service.clone();
    let job = Arc::new(Transfer::default());
    device.saving = Some(job.clone());
    device.notice = None;
    device.shown = true;
    let stamp = device.stamp;
    Task::perform(
        async move {
            let Some(store) = auth
                .saved_library(account, Some(server))
                .await
                .ok()
                .flatten()
            else {
                return (None, false);
            };
            let saved = net.save(&store, selection, kbps, &job).await.is_some();
            (Some(store), saved)
        },
        move |(store, ok)| event(stamp, Event::Done(store, ok)),
    )
}

fn open(
    state: &mut State,
    key: offline::CatalogLocalStep,
) -> Task<DomainMessage> {
    if !playback::can_start(state) {
        return Task::none();
    }
    let d = &mut state.catalog.downloads;
    let Some(store) = d.store.clone() else {
        return Task::none();
    };
    if d.busy || d.reader.is_some() || d.saving.is_some() {
        return Task::none();
    }
    d.busy = true;
    let stamp = d.stamp;
    let window = d.order.as_ref().map_or_else(Vec::new, |o| o.window(0));
    Task::perform(reader::prepare(store, key, window), move |ready| {
        event(stamp, Event::Ready(ready))
    })
}

pub(super) fn toggle(state: &mut State) -> Task<DomainMessage> {
    let d = &mut state.catalog.downloads;
    d.shown = !d.shown;
    if !d.shown {
        d.shelf.close();
    }
    if d.shown && !d.busy {
        refresh(state)
    } else {
        Task::none()
    }
}

pub(super) fn handle(
    state: &mut State,
    stamp: Uuid,
    action: Event,
) -> DomainUpdateResult {
    if state.catalog.downloads.stamp != stamp
        || !state.catalog.downloads.matches(state)
    {
        return none();
    }
    let d = &mut state.catalog.downloads;
    match action {
        Event::Listen(id, command) => {
            return listening::apply(state, id, command);
        }
        Event::QueueLabels(id, token, labels) => {
            if let Some(r) = d.reader.as_mut().filter(|r| r.input.valid()) {
                r.page.install(id, token, labels);
            }
        }
        Event::Lyrics(attempt, sheet, action) => {
            use crate::domains::player::{
                messages::PlayerMessage, update::update_player,
            };
            let Some(reader) = d.reader.as_mut().filter(|r| {
                r.attempt == attempt
                    && r.lyrics.sheet == sheet
                    && r.input.valid()
                    && !r.input.item.playback.video
                    && state.domains.player.state.playback_attempt == attempt
            }) else {
                return none();
            };
            let Some(notes) = reader.input.item.media.as_ref() else {
                return none();
            };
            let offset = reader.page.offset;
            if let Some(at) = reader.lyrics.act(notes, sheet, action, offset) {
                return update_player(
                    state,
                    PlayerMessage::SeekTo(std::time::Duration::from_millis(at)),
                );
            }
            return none();
        }
        Event::Restored(store) if d.opening => {
            d.opening = false;
            d.store = store.filter(|s| s.current());
            return done(refresh(state));
        }
        Event::Synced(id, ok) if d.sync == Some(id) => {
            d.sync = None;
            if !ok {
                d.notice =
                    Some("Could not sync all playback. Reconnect to retry.");
            }
            if !d.busy {
                return done(refresh(state));
            }
        }
        Event::Toggle => return done(toggle(state)),
        Event::Shelf(command) => return shelf::handle(state, command),
        Event::Limit(gib)
            if !d.busy
                && d.saving.is_none()
                && d.reader.is_none()
                && d.limits_gib.contains(&gib)
                && gib != d.limit_gib =>
        {
            let Some(store) = d.store.clone() else {
                return none();
            };
            d.busy = true;
            return done(Task::perform(
                async move {
                    access(&store, move |s| s.set_limit(gib)).await.is_some()
                },
                move |ok| event(stamp, Event::LimitSaved(ok)),
            ));
        }
        Event::LimitSaved(ok) => {
            d.busy = false;
            d.notice = if ok {
                None
            } else {
                Some(
                    "Could not change the download limit. Check the space reserved for saved items.",
                )
            };
            return done(refresh(state));
        }
        Event::List(list) if !d.busy => {
            d.list = list;
            d.page = 0;
            return done(refresh(state));
        }
        Event::Forget(id)
            if !d.busy && d.saving.is_none() && d.reader.is_none() =>
        {
            let Some(store) = d.store.clone() else {
                return none();
            };
            d.busy = true;
            d.page = 0;
            return done(Task::perform(
                async move {
                    access(&store, move |s| s.remove_list(&id)).await.is_some()
                },
                move |ok| event(stamp, Event::Removed(ok)),
            ));
        }
        Event::Page(index) if !d.busy && index < 656 => {
            d.page = index;
            return done(refresh(state));
        }
        Event::PageReady(index, entries) if index == d.page => {
            d.busy = false;
            if let Some(page) = entries {
                d.lists = page.lists.clone();
                d.reserved_bytes = page.reserved_bytes;
                d.limit_gib = (page.limit_bytes >> 30) as u16;
                d.limits_gib = page.limits_gib.clone();
                d.list = page.selected.clone();
                d.more = page.rows.len() > 50;
                d.rows = page.rows.iter().take(50).cloned().collect();
                if d.rows.is_empty() && d.page > 0 {
                    d.page = 0;
                    return done(refresh(state));
                }
                if !state.interface_mode.is_tenfoot() {
                    return done(shelf::pictures(d));
                }
            } else {
                d.notice = Some("Cannot read this device’s downloads.");
            }
        }
        Event::Cancel => {
            if let Some(job) = &d.saving {
                job.cancel();
            }
        }
        Event::Open(at, key, list)
            if d.reader.is_none()
                && d.selected_copy(at, &key, list.as_deref()).is_some() =>
        {
            let Some(store) = d.store.clone() else {
                return none();
            };
            d.busy = true;
            return done(Task::perform(
                async move {
                    access(&store, move |s| s.order(list.as_deref(), at, &key))
                        .await
                        .map(Arc::new)
                },
                move |order| event(stamp, Event::Ordered(order)),
            ));
        }
        Event::Ordered(order) => {
            d.busy = false;
            d.order = order.and_then(listening::Order::new);
            if let Some(order) = &d.order {
                let key = order.current();
                return done(open(state, key));
            }
            d.notice =
                Some("Selection changed. Check the download and try again.");
            return done(refresh(state));
        }
        Event::Ready(result) => {
            d.busy = false;
            if let Some(input) = result {
                return reader::start(state, input);
            }
            d.shown = true;
            d.order = None;
            d.notice =
                Some("Download unavailable. Renew the copy when online.");
        }
        Event::Written(id, settle, ok) => {
            return done(reader::written(state, id, settle, ok));
        }
        Event::Retry => return done(reader::retry(state)),
        Event::Dismiss => {
            d.notice = None;
        }
        Event::Remove(key)
            if !d.busy && d.saving.is_none() && d.reader.is_none() =>
        {
            let Some(store) = d.store.clone() else {
                return none();
            };
            d.busy = true;
            return done(Task::perform(
                async move {
                    access(&store, move |s| s.remove(&key)).await.is_some()
                },
                move |ok| event(stamp, Event::Removed(ok)),
            ));
        }
        Event::Removed(ok) => {
            d.busy = false;
            d.notice = (!ok).then_some("Could not remove this copy.");
            return done(refresh(state));
        }
        Event::Renew(key) => {
            let Some(row) = d.rows.iter().find(|row| row.key == key).cloned()
            else {
                return none();
            };
            return done(begin(
                state,
                Selection::Title(row.title, false),
                row.audio_kbps,
            ));
        }
        Event::Done(store, ok) => {
            let paused = d.saving.take().is_some_and(|j| j.cancelled());
            d.notice = Some(if ok {
                "Saved on this device."
            } else if paused {
                "Paused. Continue a partial copy when ready."
            } else if store.is_none() {
                "Downloads require automatic sign-in and secure storage on this device."
            } else {
                "Download interrupted. Check access, free space and the download limit."
            });
            if let Some(store) = store {
                d.store = Some(store);
            }
            return done(refresh(state));
        }
        _ => {}
    }
    none()
}

#[cfg(all(test, feature = "mpv", target_os = "linux"))]
impl Device {
    pub(super) fn checked_group(&self) {
        assert!(
            self.shown && self.list.is_none() && !self.busy,
            "downloads state {:?}",
            self.notice
        );
        let list = self.lists.iter().find(|l| l.album).unwrap_or_else(|| {
            panic!(
                "album missing, saved rows {}, notice {:?}",
                self.rows.len(),
                self.notice
            )
        });
        assert_eq!(list.name, "Examples");
        assert_eq!(list.count, 2);
    }
    pub(super) fn ready_copy(&self) -> (String, i64) {
        assert!(!self.busy && self.saving.is_none());
        assert_eq!(self.notice, Some("Saved on this device."));
        let first = self.rows.first().expect("downloaded recordings");
        assert!(first.byte_len > 0 && first.byte_len == first.received);
        (first.key.clone(), first.expires_ms)
    }
    pub(super) fn checked_album(&self) -> Message {
        let list = self.lists.iter().find(|l| l.album).expect("saved album");
        assert_eq!(self.list.as_ref(), Some(&list.id));
        assert!(
            self.rows.iter().all(|r| !r.video
                && r.byte_len == r.received
                && r.received > 0)
        );
        assert_eq!(
            self.rows
                .iter()
                .map(|r| r.title.title.as_str())
                .collect::<Vec<_>>(),
            ["Calibration", "Quiet"]
        );
        Message::Device(
            self.stamp,
            Event::Open(
                self.page * 50,
                self.rows[0].key.clone(),
                self.list.clone(),
            ),
        )
    }
    pub(super) fn checked_panel(&self, key: &str) {
        self.reader
            .as_ref()
            .expect("saved recording")
            .page
            .assert_control(key);
    }
    pub(super) fn checked_song(&self) -> Option<&str> {
        Some(self.reader.as_ref()?.input.item.title.title.as_str())
    }
    pub(super) fn checked_row(&self, target: &CatalogTarget) -> Message {
        let (at, row) = self
            .rows
            .iter()
            .enumerate()
            .find(|(_, r)| &r.title.target == target)
            .unwrap_or_else(|| {
                panic!("profile copy not listed · {:?}", self.notice)
            });
        assert_eq!(row.received, row.byte_len);
        assert!(row.video && row.received > 0);
        Message::Device(
            self.stamp,
            Event::Open(
                self.page * 50 + at as u32,
                row.key.clone(),
                self.list.clone(),
            ),
        )
    }
}
