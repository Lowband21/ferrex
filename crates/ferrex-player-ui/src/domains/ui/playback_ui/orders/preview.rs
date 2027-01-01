//! A finite copy of the order at the instant Save was requested. A track
//! finishing or a later reshuffle cannot change the boundary the user saw.
use super::*;
pub(super) mod review;
use ferrex_core::api::types::collections::CollectionTarget;
use ferrex_player_kit::{
    Icon, Ink, Kit, action, dialog, dialog::Dialog, label,
};
use iced::{Alignment, widget::row};

const WINDOW: usize = 20;
struct SavedItem {
    member: Option<Uuid>,
    target: CollectionTarget,
    title: String,
    group: Option<PlayBlockKind>,
}
pub(super) struct Preview {
    pub(super) source: Option<Arc<review::Source>>,
    review: Option<review::Comparison>,
    unchanged: bool,
    pub(super) id: Uuid,
    items: Vec<SavedItem>,
    remaining: usize,
    first: usize,
    offset: usize,
}
impl Preview {
    fn capture(queue: &Queue) -> Option<Self> {
        let order = queue.order.state();
        if order.entries.is_empty() {
            return None;
        }
        let remaining = order.current_index().map_or(0, |n| {
            n + usize::from(order.cursor.is_some_and(|c| c.finished))
        });
        let blocks: HashMap<_, _> =
            order.blocks.iter().map(|b| (b.id, b.kind)).collect();
        let items = order
            .entries
            .iter()
            .map(|e| {
                Some(SavedItem {
                    member: e.source_entry,
                    target: collections::target(e)?,
                    title: queue.label(e.occurrence).into(),
                    group: e.block.and_then(|id| blocks.get(&id).copied()),
                })
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Self {
            id: Uuid::new_v4(),
            items,
            remaining,
            first: 0,
            offset: 0,
            source: None,
            review: None,
            unchanged: false,
        })
    }
}

pub(super) fn open(state: &mut State) -> Task<DomainMessage> {
    state.orders.preview =
        state.orders.current.as_ref().and_then(Preview::capture);
    if let Some(p) = state.orders.preview.as_ref()
        && let Some(source) = state
            .orders
            .current
            .as_ref()
            .and_then(|q| q.order.state().source)
    {
        return review::fetch(state, p, source);
    }
    Task::none()
}
pub(super) fn choose(state: &mut State, id: Uuid, upcoming: bool, page: usize) {
    let Some(p) = state.orders.preview.as_mut().filter(|p| p.id == id) else {
        return;
    };
    if p.review.is_some() {
        return;
    }
    p.unchanged = false;
    let first = if upcoming { p.remaining } else { 0 };
    if first < p.items.len() && page < p.items.len() - first {
        p.first = first;
        p.offset = page;
    }
}
pub(super) fn submit(state: &mut State, id: Uuid) -> Task<DomainMessage> {
    if !state
        .orders
        .preview
        .as_ref()
        .is_some_and(|p| p.id == id && p.review.is_none())
    {
        return Task::none();
    }
    let Some(p) = state.orders.preview.take() else {
        return Task::none();
    };
    let targets = p
        .items
        .into_iter()
        .skip(p.first)
        .map(|i| i.target)
        .collect();
    collections::save(state, targets)
}

pub(super) fn view<'a>(k: &Kit, p: &'a Preview) -> Dialog<'a, DomainMessage> {
    if let (Some(source), Some(review)) = (&p.source, &p.review) {
        return review::view(k, p, source, review);
    }
    let close = msg(Action::ExitPreview(p.id));
    let remaining = p.items.len() - p.remaining;
    let count = p.items.len() - p.first;
    let upcoming = p.first > 0;
    let index = p.first + p.offset;
    let switch = |tail, offset| msg(Action::Preview(p.id, tail, offset));
    let mut d=dialog(k,"Save queue",close.clone()).width(680.).scrolls("queue-save-preview")
        .say("Saves this order with duplicates. Playback and group settings stay here.")
        .push(row![
            action(k,format!("Whole queue · {}",p.items.len())).on(!upcoming).quiet()
                .on_press(switch(false,0)),
            action(k,format!("Remaining · {remaining}")).id("queue-remaining").on(upcoming).quiet().disabled(remaining==0 || p.remaining==0)
                .on_press(switch(true,0))
        ].spacing(k.px(8.)).wrap());
    for (i, item) in p.items.iter().skip(index).take(WINDOW).enumerate() {
        let (glyph, kind) = match item.group {
            Some(PlayBlockKind::Album) => (Icon::Disc3, "Album track"),
            Some(PlayBlockKind::Season) => (Icon::Tv, "Season episode"),
            Some(PlayBlockKind::Story) => (Icon::ListVideo, "Story order"),
            None => match item.target {
                CollectionTarget::Video { .. } => (Icon::Video, "Video"),
                CollectionTarget::Catalog { .. } => {
                    (Icon::Library, "Library item")
                }
            },
        };
        d = d.push(
            row![
                label(k, (p.offset + i + 1).to_string())
                    .mono()
                    .right()
                    .ink(Ink::Dim)
                    .width(k.px(34.)),
                ferrex_player_kit::tip(
                    k,
                    ferrex_player_kit::icon(k, glyph).ink(Ink::Soft),
                    kind
                ),
                label(k, item.title.as_str()).lines(2).fill()
            ]
            .spacing(k.px(10.))
            .align_y(Alignment::Center),
        );
    }
    if count > WINDOW {
        d = d.push(
            row![
                action(k, "Earlier")
                    .quiet()
                    .disabled(p.offset == 0)
                    .on_press(switch(
                        upcoming,
                        p.offset.saturating_sub(WINDOW)
                    )),
                label(
                    k,
                    format!(
                        "{}–{} of {count}",
                        p.offset + 1,
                        (p.offset + WINDOW).min(count)
                    )
                ),
                action(k, "Later")
                    .quiet()
                    .disabled(p.offset + WINDOW >= count)
                    .on_press(switch(upcoming, p.offset + WINDOW))
            ]
            .spacing(k.px(8.))
            .align_y(Alignment::Center),
        );
    }
    if p.unchanged {
        d = d.say("The saved order is already the same.");
    } else if p.source.is_some() {
        d = d.action(
            action(k, "Review changes to source")
                .quiet()
                .id("queue-review-source")
                .on_press(msg(Action::ReviewOrder(p.id))),
        );
    }
    d.action(action(k, "Back").id("queue-save-cancel").on_press(close))
        .action(
            action(k, "Choose collection")
                .lead()
                .id("queue-save-choose")
                .on_press(msg(Action::SavePreview(p.id))),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preview_freezes_repeats_and_the_current_boundary() {
        let mut q = Queue::default();
        for n in [1, 2, 1] {
            let item = ItemRef {
                library: LibraryId(Uuid::from_u128(82)),
                item: ferrex_core::api::types::catalog::ItemId(
                    Uuid::from_u128(n),
                ),
            };
            assert!(q.append(
                Selection::single(
                    PlayTarget::catalog(item),
                    format!("Song {n}")
                ),
                Place::Append
            ));
        }
        let start = q
            .order
            .start(q.order.state().entries[1].occurrence)
            .unwrap();
        assert!(q.order.acknowledge(start));
        let p = Preview::capture(&q).unwrap();
        assert_eq!(p.remaining, 1);
        let next = q
            .order
            .ended(start.cursor.play, true)
            .unwrap()
            .start
            .unwrap();
        assert!(q.order.acknowledge(next));
        assert_eq!(p.items.len(), 3);
        assert_eq!(p.items[p.remaining].title, "Song 2");
        assert_eq!(p.items[0].title, p.items[2].title);
        assert_eq!(Preview::capture(&q).unwrap().remaining, 2);
    }
}
