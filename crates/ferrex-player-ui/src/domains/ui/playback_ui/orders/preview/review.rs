//! Review the frozen sequence before changing its manual source.
//! The ordinary collection writer owns conflict handling and lost replies.
use super::*;
use ferrex_core::api::types::collections::{
    CollectionDuplicatePolicy, CollectionId, OrderedCollectionPage,
    ReviewedMember,
};
use ferrex_player_api::collection_authoring::CollectionAuthoringSession;
use iced::widget::container;

pub struct Source {
    session: CollectionAuthoringSession,
    page: OrderedCollectionPage,
}

pub(super) struct Comparison {
    pub(super) id: Uuid,
    members: Vec<ReviewedMember>,
    additions: usize,
    removed: HashSet<Uuid>,
    repeats: bool,
    offset: usize,
}

pub(in super::super) fn fetch(
    state: &State,
    p: &Preview,
    source: OrderSource,
) -> Task<DomainMessage> {
    let Some((id, rev)) = source.collection.zip(source.revision) else {
        return Task::none();
    };
    let Some(access) = state
        .content_access
        .as_ref()
        .filter(|a| a.is_current(crate::host_now()))
    else {
        return Task::none();
    };
    let capture = state
        .api_service
        .collection_authoring_session(access.account_id, access.server_id);
    let nonce = p.id;
    Task::perform(
        async move {
            let session = capture.await.ok()?;
            let page = session.ordered(CollectionId(id)).await.ok()?;
            if page.collection_id.0 != id
                || Some(page.revision) != u64::try_from(rev).ok()
                || !page.editable
                || page.record_listens != source.record_history
                || page.entries.len() != page.total
                || page
                    .entries
                    .iter()
                    .any(|e| !e.available || e.target.is_none())
            {
                return None;
            }
            Some(Arc::new(Source { session, page }))
        },
        move |answer| msg(Action::SourceChecked(nonce, answer)),
    )
}

fn compare(
    before: &[(Uuid, CollectionTarget)],
    items: &[SavedItem],
) -> Option<Comparison> {
    if items.is_empty() {
        return None;
    }
    let mut old = before.iter().copied().collect::<HashMap<_, _>>();
    if old.len() != before.len() {
        return None;
    }
    let mut additions = 0;
    let mut seen = HashSet::new();
    let mut members = Vec::with_capacity(items.len());
    for item in items {
        seen.insert(item.target);
        if let Some(id) = item.member
            && old.get(&id) == Some(&item.target)
        {
            old.remove(&id);
            members.push(ReviewedMember::Keep(id));
        } else {
            additions += 1;
            members.push(ReviewedMember::Add(item.target));
        }
    }
    if members
        .iter()
        .copied()
        .eq(before.iter().map(|(id, _)| ReviewedMember::Keep(*id)))
    {
        return None;
    }
    Some(Comparison {
        id: Uuid::new_v4(),
        members,
        additions,
        removed: old.into_keys().collect(),
        repeats: seen.len() != items.len(),
        offset: 0,
    })
}

pub(in super::super) fn show(state: &mut State, id: Uuid) {
    let Some(p) = state
        .orders
        .preview
        .as_mut()
        .filter(|p| p.id == id && p.review.is_none())
    else {
        return;
    };
    let Some(source) = p.source.as_ref() else {
        return;
    };
    let before = source
        .page
        .entries
        .iter()
        .filter_map(|e| Some((e.id, e.target?)))
        .collect::<Vec<_>>();
    if before.len() != source.page.total {
        return;
    }
    p.review = compare(&before, &p.items[p.first..]);
    p.unchanged = p.review.is_none();
}

pub(in super::super) fn turn(
    state: &mut State,
    id: Uuid,
    offset: Option<usize>,
) {
    let Some(p) = state.orders.preview.as_mut() else {
        return;
    };
    let Some(review) = p.review.as_mut().filter(|r| r.id == id) else {
        return;
    };
    let Some(offset) = offset else {
        p.review = None;
        return;
    };
    let Some(source) = p.source.as_ref() else {
        return;
    };
    if offset < review.members.len().max(source.page.entries.len())
        && offset % WINDOW == 0
    {
        review.offset = offset;
    }
}

pub(in super::super) fn apply(
    state: &mut State,
    id: Uuid,
) -> Task<DomainMessage> {
    let Some(preview) = state.orders.preview.as_ref() else {
        return Task::none();
    };
    let Some(review) = preview.review.as_ref().filter(|r| r.id == id) else {
        return Task::none();
    };
    let Some(source) = preview.source.clone() else {
        return Task::none();
    };
    let members = review.members.clone();
    let repeats = review.repeats;
    state.orders.preview = None;
    state.orders.panel = Panel::Closed;
    crate::domains::ui::collections::ordered::replace_from_review(
        state,
        source.session.clone(),
        source.page.clone(),
        members,
        repeats,
    )
}

pub(super) fn view<'a>(
    k: &Kit,
    p: &'a Preview,
    source: &'a Source,
    review: &'a Comparison,
) -> Dialog<'a, DomainMessage> {
    let before = &source.page;
    let after = &p.items[p.first..];
    let offset = review.offset;
    let id = review.id;
    let turn = |offset| msg(Action::ComparisonPage(id, offset));
    let back = turn(None);
    let total = before.entries.len().max(after.len());
    let heading = |title: String| {
        container(label(k, title).strong().lines(2)).width(iced::Length::Fill)
    };
    let changes = match (review.additions, review.removed.len()) {
        (0, 0) => "Order only".to_owned(),
        (0, n) => format!("{n} removed"),
        (n, 0) => format!("{n} added"),
        (n, m) => format!("{n} added  ·  {m} removed"),
    };
    let mut d = dialog(k, "Review replacement", back.clone())
        .width(800.)
        .scrolls("queue-review-order")
        .note(format!("{}  ·  {changes}", before.title))
        .say(
            "Changes the order for everyone. Current playback stays unchanged.",
        );
    if after.iter().any(|i| i.group.is_some()) {
        d = d.say("Only the tracks and episodes shown will be saved.");
    }
    if review.repeats
        && before.duplicate_policy != CollectionDuplicatePolicy::KeepAll
    {
        d = d.say("Saving allows repeats in this collection.");
    }
    d = d.push(
        row![
            heading(format!("Saved · {}", before.entries.len())),
            heading(format!("Proposed · {}", after.len()))
        ]
        .spacing(k.px(14.)),
    );
    for n in offset..(offset + WINDOW).min(total) {
        let cell = |title: Option<&str>, mark: &str, ink| {
            let words = title.map_or_else(
                || "—".into(),
                |t| format!("{}   {mark}{t}", n + 1),
            );
            container(label(k, words).ink(ink).lines(2))
                .width(iced::Length::Fill)
        };
        let saved = before.entries.get(n);
        let removed =
            saved.is_some_and(|item| review.removed.contains(&item.id));
        let added =
            matches!(review.members.get(n), Some(ReviewedMember::Add(_)));
        d = d.push(
            row![
                cell(
                    saved.map(|item| item.title.as_str()),
                    if removed { "− " } else { "" },
                    if removed { Ink::Attention } else { Ink::Soft }
                ),
                cell(
                    after.get(n).map(|item| item.title.as_str()),
                    if added { "+ " } else { "" },
                    if added { Ink::Live } else { Ink::Text }
                )
            ]
            .spacing(k.px(14.)),
        );
    }
    if total > WINDOW {
        d = d.push(
            row![
                action(k, "Earlier")
                    .quiet()
                    .disabled(offset == 0)
                    .on_press(turn(Some(offset.saturating_sub(WINDOW)))),
                label(
                    k,
                    format!(
                        "{}–{} of {total}",
                        offset + 1,
                        (offset + WINDOW).min(total)
                    )
                ),
                action(k, "Later")
                    .quiet()
                    .disabled(offset + WINDOW >= total)
                    .on_press(turn(Some(offset + WINDOW)))
            ]
            .spacing(k.px(8.))
            .align_y(Alignment::Center),
        );
    }
    d.starts_on("queue-replace-back")
        .action(action(k, "Back").id("queue-replace-back").on_press(back))
        .action(
            action(k, "Replace saved order")
                .id("queue-replace-confirm")
                .on_press(msg(Action::ReplaceSource(id))),
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn matching_by_member_preserves_the_second_copy_and_never_reuses_an_id() {
        let target = collections::target(&song(2)).unwrap();
        let a = Uuid::new_v4();
        let b = Uuid::new_v4();
        let old = [(a, target), (b, target)];
        let row = |member| SavedItem {
            member: Some(member),
            target,
            group: None,
            title: String::from("Song"),
        };
        assert!(compare(&old, &[row(a), row(b)]).is_none());
        let change = compare(&old, &[row(b), row(b)]).unwrap();
        assert_eq!(
            change.members,
            [ReviewedMember::Keep(b), ReviewedMember::Add(target)]
        );
        assert_eq!(change.additions, 1);
        assert_eq!(change.removed, HashSet::from([a]));
        assert!(change.repeats);
    }
    fn song(n: u128) -> PlayEntry {
        let item = ItemRef {
            library: LibraryId(Uuid::from_u128(6)),
            item: ferrex_core::api::types::catalog::ItemId(Uuid::from_u128(n)),
        };
        play_order::entry(PlayTarget::catalog(item), EntryStart::Beginning)
    }
}
