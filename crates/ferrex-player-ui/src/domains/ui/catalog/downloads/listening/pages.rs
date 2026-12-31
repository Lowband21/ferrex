//! A page is indexed by playable occurrence, not the file's catalogue
//! position. Unavailable rows in the download directory leave sparse slots.
use super::*;
use iced::widget::column;

const PAGE: usize = 24;
pub(in super::super) type Labels = Vec<Option<(String, i64)>>;

pub(in super::super) fn labels(
    s: &offline::Shelf,
    window: &[offline::CatalogLocalStep],
) -> Labels {
    window
        .iter()
        .take(PAGE)
        .map(|step| s.step_label(step).ok())
        .collect()
}

impl Order {
    fn remaining(&self) -> usize {
        self.list.steps.len().saturating_sub(self.index + 1)
    }
    pub(in super::super) fn window(
        &self,
        offset: usize,
    ) -> Vec<offline::CatalogLocalStep> {
        if !offset.is_multiple_of(PAGE) || offset >= self.remaining() {
            return vec![];
        }
        let start = self.index + 1 + offset;
        self.list.steps[start..]
            .iter()
            .take(PAGE)
            .cloned()
            .collect()
    }
}

#[derive(Default)]
pub(super) struct Slots {
    pending: Option<(Uuid, usize)>,
    shown: Option<(usize, Arc<Labels>)>,
    failed: Option<usize>,
}

impl Page {
    pub(in super::super) fn install(
        &mut self,
        id: Uuid,
        token: Uuid,
        names: Arc<Labels>,
    ) {
        if self.id == id
            && let Some((_, at)) =
                self.slots.pending.take_if(|(t, _)| *t == token)
        {
            // A nonempty window always has one result (possibly None)
            // per slot. An empty reply means the store failed to open.
            // Keep the last good page and allow the request to be retried.
            if names.is_empty() {
                self.slots.failed = Some(at);
            } else {
                self.slots.failed = None;
                self.slots.shown = Some((at, names));
            }
        }
    }

    pub(super) fn fetch(
        &mut self,
        stamp: Uuid,
        store: Arc<SavedLibrary>,
        order: &Order,
        offset: usize,
    ) -> Task<DomainMessage> {
        let id = self.id;
        if self.slots.pending.is_some() {
            return Task::none();
        }
        let window = order.window(offset);
        if window.is_empty() {
            return Task::none();
        }
        let token = Uuid::new_v4();
        self.slots.pending = Some((token, offset));
        self.slots.failed = None;
        Task::perform(
            async move {
                access(&store, move |s| Ok(labels(s, &window)))
                    .await
                    .unwrap_or_default()
            },
            move |names| {
                event(stamp, Event::QueueLabels(id, token, Arc::new(names)))
            },
        )
    }
}

pub(super) fn view<'a>(
    k: &Kit,
    reader: &'a reader::Reader,
    order: &Order,
    size: Size,
    send: impl Fn(Control) -> DomainMessage,
) -> View<'a> {
    let slots = &reader.page.slots;
    let name = reader.input.item.title.title.as_str();
    let (at, labels) = slots
        .shown
        .as_ref()
        .map_or((0, &reader.input.upcoming), |(at, labels)| {
            (*at, labels.as_ref())
        });
    let end = at.saturating_add(PAGE).min(order.remaining());
    let busy = slots.pending.is_some();
    let mut bar = row![
        label(
            k,
            format!("{} of {}", order.index + 1, order.list.steps.len())
        )
        .ink(Ink::Soft)
        .size(Type::Small)
        .fill()
    ]
    .spacing(k.px(4.))
    .align_y(Alignment::Center);
    if order.remaining() > PAGE {
        let status = if busy {
            "Loading…".to_owned()
        } else {
            format!("{}–{}", order.index + 2 + at, order.index + 1 + end)
        };
        bar =
            bar.push(label(k, status).ink(Ink::Soft).size(Type::Small))
                .push(
                    action(k, "Earlier tracks")
                        .quiet()
                        .id("offline-queue-earlier")
                        .only_icon(Icon::ChevronLeft)
                        .on_press_maybe((!busy && at > 0).then(|| {
                            send(Control::Page(at.saturating_sub(PAGE)))
                        })),
                )
                .push(
                    action(k, "Later tracks")
                        .quiet()
                        .id("offline-queue-later")
                        .only_icon(Icon::ChevronRight)
                        .on_press_maybe(
                            (!busy && end < order.remaining())
                                .then(|| send(Control::Page(end))),
                        ),
                );
    }
    let mut items = column![
        entry(k, name)
            .selected(true)
            .first()
            .detail("Now playing", Ink::Soft)
    ]
    .spacing(k.px(4.));
    let now = chrono::Utc::now().timestamp_millis();
    for n in at..end {
        let index = order.index + 1 + n;
        let title = labels
            .get(n - at)
            .and_then(Option::as_ref)
            .filter(|(_, expires)| *expires > now);
        let item = if let Some((title, _)) = title {
            entry(k, title.as_str())
                .first()
                .icon(Icon::Play)
                .on_press(send(Control::Select(index)))
        } else {
            entry(k, format!("Item {} unavailable", index + 1))
                .first()
                .detail("Check downloads", Ink::Dim)
        };
        items = items.push(item);
    }
    let limit = (size.height - k.px(362.)).max(k.px(98.));
    let retry = slots.failed.map(|offset| {
        row![
            label(k, "Couldn’t open that page.")
                .ink(Ink::Soft)
                .size(Type::Small)
                .fill(),
            action(k, "Try again")
                .quiet()
                .id("offline-queue-retry")
                .on_press(send(Control::Page(offset)))
        ]
        .align_y(Alignment::Center)
    });
    column![
        bar,
        retry,
        container(scroll(k, items).height(Length::Shrink)).max_height(limit)
    ]
    .spacing(k.px(8.))
    .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn pending_page_survives_late_results_and_a_failed_read_keeps_the_last_page()
     {
        let id = Uuid::new_v4();
        let token = Uuid::new_v4();
        let shown = Arc::new(vec![None]);
        let mut page = Page {
            id,
            panel: ListeningPanel::UpNext,
            settings: false,
            offset: 0,
            notice: None,
            slots: Slots {
                pending: Some((token, PAGE * 2)),
                shown: Some((PAGE, shown.clone())),
                failed: None,
            },
        };
        page.install(Uuid::new_v4(), token, shown.clone());
        page.install(id, Uuid::new_v4(), shown.clone());
        assert_eq!(page.slots.pending, Some((token, PAGE * 2)));
        page.install(id, token, Arc::new(vec![]));
        assert_eq!(page.slots.failed, Some(PAGE * 2));
        assert_eq!(page.slots.shown.as_ref().unwrap().0, PAGE);
        let retry = Uuid::new_v4();
        page.slots.pending = Some((retry, PAGE * 2));
        page.install(id, token, shown.clone());
        assert_eq!(page.slots.pending, Some((retry, PAGE * 2)));
        page.install(id, retry, shown);
        assert!(page.slots.failed.is_none() && page.slots.pending.is_none());
        assert_eq!(page.slots.shown.as_ref().unwrap().0, PAGE * 2);
    }
    #[test]
    fn late_pages_keep_exact_slots_and_reject_stale_navigation() {
        let steps = (0..58)
            .map(|i| offline::CatalogLocalStep {
                key: format!("pin-{}", i % 2),
                slot: i * 7,
                independent: None,
            })
            .collect();
        let mut order = Order::new(Arc::new(offline::CatalogLocalOrder {
            steps,
            index: 2,
        }))
        .unwrap();
        assert_eq!(order.window(0)[0].slot, 3 * 7);
        assert_eq!(order.window(PAGE)[0].slot, 27 * 7);
        assert_eq!(order.window(2 * PAGE).len(), 7);
        assert!(order.window(1).is_empty());
        assert!(order.window(usize::MAX).is_empty());
        assert!(order.request(57));
        assert_eq!(order.advance(false).unwrap().slot, 57 * 7);
        assert!(order.window(0).is_empty());
    }
}
