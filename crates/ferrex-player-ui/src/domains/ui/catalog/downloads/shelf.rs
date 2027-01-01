//! Desktop Downloads uses the library's controls and switches between
//! saved orders and individual files. Navigation needs no network call.
use super::*;
use ferrex_player_kit::{
    Icon, Ink, Kit, Type, action, choice, entry, label, panel, rule, scroll,
    tone,
};
use iced::{
    Alignment, Element, Length, Size,
    widget::{column, container, row},
};
use std::sync::atomic::Ordering;

mod pictures;

type View = Element<'static, DomainMessage>;
const PER_PAGE: usize = 50;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Section {
    Albums,
    Playlists,
    Files,
}

#[derive(Clone)]
pub enum Control {
    Browse(Section, usize),
    Loaded(Uuid, pictures::Pictures),
    RemoveCopy(u32, String),
    RemoveGroup(String),
    Confirm(Uuid),
    Cancel,
}

impl std::fmt::Debug for Control {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("DownloadControl")
    }
}

#[derive(Default)]
pub(super) struct Shelf {
    art: pictures::Cache,
    tab: Option<Section>,
    page: usize,
    removal: Option<(Uuid, Control)>,
}

impl Section {
    fn label(self) -> &'static str {
        match self {
            Self::Albums => "Albums",
            Self::Playlists => "Playlists",
            Self::Files => "Files",
        }
    }
    fn includes(self, list: &offline::CatalogLocalList) -> bool {
        match self {
            Self::Albums => list.album,
            Self::Playlists => !list.album,
            Self::Files => false,
        }
    }
    fn count(self, d: &Device) -> usize {
        d.lists.iter().filter(|l| self.includes(l)).count()
    }
}

impl Shelf {
    fn tab(&self, d: &Device) -> Section {
        let here = |tab: &Section| {
            *tab == Section::Files || d.lists.iter().any(|l| tab.includes(l))
        };
        self.tab
            .filter(here)
            .or_else(|| {
                [Section::Albums, Section::Playlists].into_iter().find(here)
            })
            .unwrap_or(Section::Files)
    }
    pub(super) fn reset_prompt(&mut self) {
        self.removal = None;
    }
    pub(super) fn close(&mut self) {
        self.reset_prompt();
        self.art = Default::default();
    }
}

fn removable(d: &Device, control: &Control) -> Option<(String, Event)> {
    if !d.shown || d.busy || d.reader.is_some() || d.saving.is_some() {
        return None;
    }
    match control {
        Control::RemoveCopy(at, key) => {
            if d.list.is_none() && d.shelf.tab(d) != Section::Files {
                return None;
            }
            let local = super::visible_slot(d.page, *at)?;
            let item = d.rows.get(local).filter(|item| &item.key == key)?;
            Some((
                format!(
                    "Remove “{}” from this device and every downloaded list that uses it? The server copy stays available.",
                    item.title.title
                ),
                Event::Remove(key.clone()),
            ))
        }
        Control::RemoveGroup(id) => {
            let list = d
                .lists
                .iter()
                .find(|l| &l.id == id && d.list.as_ref() == Some(id))?;
            Some((
                format!(
                    "Remove “{}” from Downloads? Keep its files under Files on this device.",
                    list.name
                ),
                Event::Forget(id.clone()),
            ))
        }
        _ => None,
    }
}

pub(super) fn pictures(d: &mut Device) -> Task<DomainMessage> {
    pictures::refresh(d)
}

pub(super) fn handle(
    state: &mut State,
    control: Control,
) -> DomainUpdateResult {
    let d = &mut state.catalog.downloads;
    if !d.shown {
        return none();
    }
    if let Control::Loaded(id, pics) = control {
        d.shelf.art.receive(id, pics);
        return none();
    }
    if d.busy {
        return none();
    }
    let stamp = d.stamp;
    match control {
        Control::Browse(tab, page) => {
            if d.list.is_some()
                || (tab != Section::Files
                    && tab.count(d) <= page.saturating_mul(PER_PAGE))
            {
                return none();
            }
            d.shelf = Shelf {
                tab: Some(tab),
                page,
                ..Default::default()
            };
            if tab == Section::Files && d.page > 0 {
                d.page = 0;
                return done(refresh(state));
            }
            return done(pictures(d));
        }
        Control::Cancel => d.shelf.reset_prompt(),
        Control::Confirm(id) => {
            if let Some((token, request)) = &d.shelf.removal
                && id == *token
                && let Some((_, command)) = removable(d, request)
            {
                d.shelf.reset_prompt();
                return super::handle(state, stamp, command);
            }
        }
        requested if removable(d, &requested).is_some() => {
            d.shelf.removal = Some((Uuid::new_v4(), requested))
        }
        _ => {}
    }
    none()
}

fn bytes(reserved: u64) -> String {
    if reserved < 1 << 30 {
        format!("{} MiB", reserved.div_ceil(1 << 20))
    } else {
        format!("{:.1} GiB", reserved as f64 / (1u64 << 30) as f64)
    }
}

fn copy_row(
    k: &Kit,
    state: &State,
    at: u32,
    item: &Entry,
    now: i64,
    online: bool,
    narrow: bool,
) -> View {
    let d = &state.catalog.downloads;
    let available = !d.busy && d.reader.is_none() && d.saving.is_none();
    let switch = d.reader.is_some()
        && !d.busy
        && d.saving.is_none()
        && !reader::failed(d)
        && crate::domains::ui::playback_ui::orders::can_switch_copy(state);
    let complete = item.byte_len > 0 && item.received == item.byte_len;
    let ready = complete && item.expires_ms > now;
    let position = if item.byte_len > 0 {
        (item.received as f32 / item.byte_len as f32).clamp(0., 1.)
    } else {
        0.
    };
    let status = if !complete {
        format!("{}% saved", (position * 100.) as u32)
    } else if ready {
        chrono::DateTime::from_timestamp_millis(item.expires_ms).map_or_else(
            || "Available".into(),
            |until| {
                format!(
                    "Until {}",
                    until.with_timezone(&chrono::Local).format("%b %e, %H:%M")
                )
            },
        )
    } else {
        "Expired".into()
    };
    let mut detail = vec![status];
    if item.local_position_only {
        detail.push("Local position only".into());
    }
    detail.extend(item.artist.iter().chain(item.album.iter()).cloned());
    if let Some(rate) = item.audio_kbps {
        detail.push(format!("AAC {rate} kbps"));
    }
    let mut row = entry(k, item.title.title.clone())
        .first()
        .height(62.)
        .detail(detail.join(" · "), if ready { Ink::Soft } else { Ink::Dim })
        .progress((!complete).then_some(position));
    if !narrow {
        let cover = d.shelf.art.pictures.active(&item.key, now);
        if item.album.is_some() || cover.is_some() {
            let side = k.px(40.);
            row = row.lead(
                super::super::view::scoped_cover(
                    &item.title,
                    Size::new(side, side),
                    cover,
                    false,
                    item.album.as_deref(),
                )
                .map(DomainMessage::Ui),
            );
        } else {
            row = row.icon(if item.video { Icon::Video } else { Icon::Music });
        }
    }
    let send = |what| event(d.stamp, what);
    let play = if item.resume_ms.is_some() {
        "Resume"
    } else {
        "Play"
    };
    let mut actions = row![].align_y(Alignment::Center).spacing(k.px(4.));
    if ready {
        let btn = action(k, play)
            .quiet()
            .id(format!("saved-play-{at}"))
            .on_press_maybe((available || switch).then(|| {
                send(Event::Open(at, item.key.clone(), d.list.clone()))
            }));
        actions = actions.push(if narrow {
            btn.only_icon(Icon::Play)
        } else {
            btn.icon(Icon::Play)
        });
    }
    let renew = action(k, if complete { "Renew" } else { "Continue" })
        .quiet()
        .id(format!("saved-renew-{at}"))
        .on_press_maybe(
            (available && online).then(|| send(Event::Renew(item.key.clone()))),
        );
    let trash = action(k, "Remove from this device")
        .quiet()
        .only_icon(Icon::Trash2)
        .id(format!("saved-remove-{at}"))
        .on_press_maybe(available.then(|| {
            send(Event::Shelf(Control::RemoveCopy(at, item.key.clone())))
        }));
    actions = actions
        .push(if narrow {
            renew.only_icon(Icon::RefreshCw)
        } else {
            renew
        })
        .push(trash);
    row![row, actions].align_y(Alignment::Center).into()
}

pub(super) fn view(state: &State) -> View {
    let k = &state.domains.ui.state.size_provider.kit();
    let d = &state.catalog.downloads;
    let narrow = state.window_size.width / k.scale() < 660.;
    let stamp = d.stamp;
    let send = move |what| event(stamp, what);
    let tab = d.shelf.tab(d);
    let available = !d.busy && d.reader.is_none() && d.saving.is_none();
    let online = network(state).is_some();
    let selected = d
        .list
        .as_ref()
        .and_then(|id| d.lists.iter().find(|l| l.id == *id));
    let mut content = column![].spacing(k.px(12.));
    let title =
        selected.map_or_else(|| "Downloads".into(), |list| list.name.clone());
    let back = if selected.is_some() {
        Event::List(None)
    } else {
        Event::Toggle
    };
    let head = row![
        action(
            k,
            if selected.is_some() {
                "All downloads"
            } else {
                "Back"
            }
        )
        .quiet()
        .only_icon(Icon::ArrowLeft)
        .id("saved-back")
        .on_press_maybe((selected.is_none() || !d.busy).then(|| send(back))),
        label(k, title)
            .size(Type::Statement)
            .strong()
            .width(Length::Fill),
        label(k, if online { "This device" } else { "Offline" })
            .ink(Ink::Soft)
            .size(Type::Small)
    ]
    .spacing(k.px(6.))
    .align_y(Alignment::Center);
    content = content.push(head);
    if let Some(list) = selected {
        let title = if list.album {
            "Downloaded album"
        } else {
            "Downloaded playlist"
        };
        let subtitle = if list.record_listens {
            title.to_owned()
        } else {
            format!("{title} · Independent")
        };
        let forget =
            action(
                k,
                if list.album {
                    "Remove album grouping"
                } else {
                    "Remove list only"
                },
            )
            .quiet()
            .id("saved-remove-group")
            .on_press_maybe(available.then(|| {
                send(Event::Shelf(Control::RemoveGroup(list.id.clone())))
            }));
        content = content.push(
            row![
                label(k, subtitle).ink(Ink::Soft).width(Length::Fill),
                if narrow {
                    forget.only_icon(Icon::Trash2)
                } else {
                    forget.icon(Icon::Trash2)
                }
            ]
            .align_y(Alignment::Center),
        );
    } else {
        if !d.limits_gib.is_empty() {
            let used =
                label(k, format!("{} reserved", bytes(d.reserved_bytes)))
                    .ink(Ink::Soft)
                    .width(Length::Fill);
            let limit = choice(
                k,
                d.limits_gib.iter().map(|n| (*n, format!("{n} GiB"))),
                Some(&d.limit_gib),
                move |n| event(stamp, Event::Limit(n)),
            )
            .width(k.px(112.))
            .disabled(!available);
            content = content.push(
                row![used, label(k, "Limit").ink(Ink::Soft), limit]
                    .spacing(k.px(8.))
                    .align_y(Alignment::Center),
            );
        }
        if !d.lists.is_empty() {
            let mut tabs = row![].spacing(k.px(4.));
            for section in [Section::Albums, Section::Playlists, Section::Files]
            {
                if section != Section::Files && section.count(d) == 0 {
                    continue;
                }
                tabs = tabs.push(
                    action(k, section.label())
                        .quiet()
                        .on(section == tab)
                        .id(format!("saved-tab-{}", section.label()))
                        .on_press_maybe((!d.busy).then(|| {
                            send(Event::Shelf(Control::Browse(section, 0)))
                        })),
                );
            }
            content = content.push(tabs.wrap());
        }
    }
    if let Some(job) = &d.saving {
        let percent = job.percent.load(Ordering::Relaxed);
        content = content.push(
            row![
                entry(k, format!("Downloading · {percent}%"))
                    .first()
                    .progress(Some(percent as f32 / 100.)),
                action(k, "Pause")
                    .quiet()
                    .icon(Icon::Pause)
                    .on_press(send(Event::Cancel))
            ]
            .align_y(Alignment::Center),
        );
    }
    if let Some(notice) = d.notice {
        let retry = reader::failed(d);
        content = content.push(
            row![
                label(k, notice).lines(3).width(Length::Fill),
                action(k, if retry { "Retry save" } else { "Dismiss" })
                    .quiet()
                    .on_press(send(if retry {
                        Event::Retry
                    } else {
                        Event::Dismiss
                    }))
            ]
            .spacing(k.px(8.))
            .align_y(Alignment::Center),
        );
    }
    if let Some((id, request)) = &d.shelf.removal
        && let Some((explain, _)) = removable(d, request)
    {
        let controls = row![
            action(k, "Cancel")
                .quiet()
                .id("saved-cancel-remove")
                .on_press(send(Event::Shelf(Control::Cancel))),
            action(k, "Remove")
                .danger()
                .id("saved-confirm-remove")
                .on_press(send(Event::Shelf(Control::Confirm(*id)))),
        ]
        .spacing(k.px(6.));
        content = content
            .push(rule(tone::seam()))
            .push(label(k, explain).lines(4))
            .push(controls);
    }
    let mut rows = column![rule(tone::seam())];
    let grouped = selected.is_none() && tab != Section::Files;
    let (page, more) = if grouped {
        let count = tab.count(d);
        let page = d.shelf.page.min(count.saturating_sub(1) / PER_PAGE);
        for (index, list) in d
            .lists
            .iter()
            .filter(|l| tab.includes(l))
            .enumerate()
            .skip(page * PER_PAGE)
            .take(PER_PAGE)
        {
            let unit = if list.count == 1 { "track" } else { "tracks" };
            let note = if list.record_listens {
                ""
            } else {
                " · Independent"
            };
            let mut line = entry(k, list.name.clone())
                .first()
                .height(68.)
                .detail(format!("{} {unit}{note}", list.count), Ink::Soft)
                .id(format!("saved-order-{index}"));
            if list.album {
                let side = k.px(48.);
                let now = chrono::Utc::now().timestamp_millis();
                if let Some(handle) = d.shelf.art.pictures.active(&list.id, now)
                {
                    line = line.lead(
                        iced::widget::image(handle.clone())
                            .width(side)
                            .height(side)
                            .border_radius(k.px(4.))
                            .content_fit(iced::ContentFit::Contain),
                    );
                } else {
                    line = line.lead(
                        crate::domains::ui::widgets::image_for::album_tile(
                            &list.name,
                            Size::new(side, side),
                            k.px(4.),
                        )
                        .map(DomainMessage::Ui),
                    );
                }
            } else {
                line = line.icon(Icon::ListMusic);
            }
            if !d.busy {
                line = line.on_press(send(Event::List(Some(list.id.clone()))));
            }
            rows = rows.push(line).push(rule(tone::seam()));
        }
        (page, (page + 1) * PER_PAGE < count)
    } else {
        let now = chrono::Utc::now().timestamp_millis();
        for (i, item) in d.rows.iter().enumerate() {
            rows = rows
                .push(copy_row(
                    k,
                    state,
                    d.page * 50 + i as u32,
                    item,
                    now,
                    online,
                    narrow,
                ))
                .push(rule(tone::seam()));
        }
        if d.rows.is_empty() && d.saving.is_none() {
            let note = if d.busy {
                "Checking this device…"
            } else if selected.is_some() {
                "No files are available in this list."
            } else {
                "No downloads on this device."
            };
            rows = rows.push(
                container(label(k, note).ink(Ink::Soft)).padding(k.px(20.)),
            );
        }
        (d.page as usize, d.more)
    };
    content = content.push(
        scroll(k, rows)
            .id(format!("saved-items-{tab:?}-{grouped}-{page}"))
            .height(Length::Fill),
    );
    if page > 0 || more {
        let turn = |at| {
            send(if grouped {
                Event::Shelf(Control::Browse(tab, at))
            } else {
                Event::Page(at as u32)
            })
        };
        content = content.push(
            row![
                action(k, "Previous")
                    .quiet()
                    .only_icon(Icon::ChevronLeft)
                    .on_press_maybe(
                        (page > 0 && !d.busy).then(|| turn(page - 1))
                    ),
                label(k, format!("Page {}", page + 1)),
                action(k, "More")
                    .quiet()
                    .only_icon(Icon::ChevronRight)
                    .on_press_maybe((more && !d.busy).then(|| turn(page + 1)))
            ]
            .align_y(Alignment::Center)
            .spacing(k.px(6.)),
        );
    }
    let hint = if d.rows.iter().any(|item| item.local_position_only) {
        "Renew to sync positions saved only on this device. Signing out removes downloads."
    } else if !online {
        "Reconnect to renew downloads. Signing out removes them from this device."
    } else {
        "Signing out removes downloads from this device."
    };
    content =
        content.push(label(k, hint).ink(Ink::Dim).size(Type::Small).lines(2));
    let page = container(content)
        .padding(k.px(if narrow { 14. } else { 26. }))
        .width(Length::Fill)
        .max_width(k.px(1040.))
        .height(Length::Fill);
    panel(container(page).center_x(Length::Fill)).into()
}
