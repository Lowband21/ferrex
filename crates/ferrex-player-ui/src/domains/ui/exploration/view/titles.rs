//! What can be done with one title of a draft, and the titles that it
//! considered and did not pick.
use super::super::presentation::why;
use super::{
    Message, choice_title, helper, is_showing, message, slot, step, turn,
};
use crate::{common::messages::DomainMessage, state::State};
use ferrex_core::api::types::semantic_discovery::{
    DiscoveryConsideredSort, DiscoveryRefinementScope,
};
use ferrex_model::MediaID;
use ferrex_player_kit::{
    Icon, Ink, Kit, Type, action, ends, height, icon, label,
    notice::working,
    paint::{Paint, Side},
    prose, space, surface, tone,
};
use iced::{
    Alignment, Element, Length, Padding,
    widget::{Column, Row, container, row},
};

/// Whether this page of them has titles of the kind that is shown.
fn any_visible(state: &State) -> bool {
    let kind = state.domains.search.state.media_tab;
    state.domains.ui.state.exploration.alternative_count(kind) > 0
}

/// The head of the titles that were not picked. They follow the picks, also
/// while a change of the picks is reviewed.
pub fn considered(
    state: &State,
    scale: f32,
) -> Option<Element<'_, DomainMessage>> {
    let e = &state.domains.ui.state.exploration;
    e.journal.as_ref()?;
    let proposal = e.displayed()?.record.proposal.as_ref()?;
    let evaluation = proposal.evaluation.as_ref()?;
    if !is_showing(state) || evaluation.evaluated_count == 0 {
        return None;
    }
    let kit = &Kit::new(scale);
    let loading = e.displayed_considered_loading();
    let waits = loading.then(|| {
        let words = label(kit, "Loading considered titles…")
            .size(Type::Small)
            .ink(Ink::Soft);
        row![working(kit), words]
            .spacing(kit.px(space::SMALL))
            .align_y(Alignment::Center)
    });
    let name = label(kit, "Also considered").size(Type::Heading);
    let name = Row::new()
        .push(name.strong().ink(Ink::Soft))
        .push(waits)
        .spacing(kit.px(space::GAP))
        .align_y(Alignment::Center);
    let browse = !loading && e.can_browse_considered();
    let chosen = e.displayed_considered_sort();
    let sorts = [
        ("Relevance", DiscoveryConsideredSort::Relevance),
        ("Title", DiscoveryConsideredSort::Title),
        ("Year", DiscoveryConsideredSort::Year),
    ];
    // They stay while another order loads, with the keyboard on one of them.
    let sorts = sorts.map(|(word, sort)| -> Element<'_, DomainMessage> {
        let sends = Message::ConsideredSort(sort);
        turn(kit, word, chosen == sort, sends, browse).into()
    });
    let sorts = Row::with_children(sorts).spacing(kit.px(space::SMALL));
    let head = ends(name, sorts)
        .gap(kit.px(space::SMALL))
        .keep(kit.px(280.0))
        .wraps();
    let more: Option<Element<'_, DomainMessage>> = if loading {
        None
    } else if e.displayed_considered_page().is_none() {
        let again = Message::BrowseConsidered(e.displayed_considered_cursor());
        let word = "Retry loading titles";
        Some(helper(kit, Icon::RefreshCw, word, again, browse).into())
    } else if !any_visible(state) {
        let words = "No other considered titles on this page.";
        Some(prose(kit, words, Type::Body, Ink::Soft).into())
    } else {
        None
    };
    let pool = Column::new()
        .push(head)
        .push(more)
        .spacing(kit.px(space::GAP));
    let pool = surface(Paint::none(), pool)
        .width(Length::Fill)
        .padding(Padding::ZERO.top(kit.px(space::EDGE)))
        .edge(Side::Top, tone::seam_strong());
    Some(container(pool).id("discovery-considered-pool").into())
}

/// What can be done with this page of them, and the way to the others.
pub fn considered_navigation(
    state: &State,
    scale: f32,
) -> Option<Element<'_, DomainMessage>> {
    let kit = &Kit::new(scale);
    let e = &state.domains.ui.state.exploration;
    let next = &e.displayed_considered_page()?.next_cursor;
    let before = !e.displayed_considered_history().is_empty();
    let ready = !e.displayed_considered_loading();
    let browse = ready && e.can_browse_considered();
    let add = step(
        kit,
        "Add visible titles",
        Message::AddConsideredPage,
        ready && e.can_edit() && any_visible(state),
    )
    .icon(Icon::Plus);
    let pages = (before || next.is_some()).then(|| {
        let previous = helper(
            kit,
            Icon::ArrowLeft,
            "Previous alternatives",
            Message::PreviousConsidered,
            browse && before,
        );
        let following = helper(
            kit,
            Icon::ArrowRight,
            "Next alternatives",
            Message::BrowseConsidered(next.clone()),
            browse && next.is_some(),
        );
        // The cursor of the next page is another one on every page.
        let following = following.id("exploration:considered-next");
        row![previous, following]
    });
    // The page tells why. Here it only says what the press came to.
    let failed = e.displayed_considered_failed().then(|| {
        label(kit, "The titles did not load")
            .size(Type::Small)
            .ink(Ink::Attention)
            .into()
    });
    let gap = Padding::ZERO.right(kit.px(space::GAP));
    let pages = Row::new()
        .push(slot(failed, gap))
        .push(pages)
        .align_y(Alignment::Center)
        .wrap();
    let line = ends(add, pages)
        .gap(kit.px(space::SMALL))
        .keep(kit.px(190.0))
        .wraps();
    Some(line.into())
}

/// How well a title fits that was not picked. The number is the one that its
/// reasons give for this very proposal, plan and evidence.
pub fn considered_confidence(
    state: &State,
    id: MediaID,
    scale: f32,
) -> Element<'_, DomainMessage> {
    let kit = &Kit::new(scale);
    let e = &state.domains.ui.state.exploration;
    let matched = e
        .displayed_considered_card(id)
        .filter(|item| item.deterministic_match);
    let words = match matched {
        Some(item) if item.matched_filter_facts.is_empty() => {
            "Matches catalog conditions".to_owned()
        }
        Some(item) => {
            format!("Matched facts · {}", item.matched_filter_facts.join(" · "))
        }
        None => {
            let target = why::target(state, id);
            let evidence = target
                .as_ref()
                .and_then(|target| why::evidence_for_target(state, target));
            match evidence.and_then(|evidence| evidence.estimated_fit) {
                Some(fit) => {
                    format!("Model estimate · {:.0}% fit", fit * 100.0)
                }
                None => "No fit estimate".to_owned(),
            }
        }
    };
    container(prose(kit, words, Type::Small, Ink::Live))
        .id(format!("considered-confidence:{id}"))
        .into()
}

/// Takes a title into the draft that was not picked.
pub fn considered_actions(
    state: &State,
    id: MediaID,
    scale: f32,
) -> Element<'_, DomainMessage> {
    let kit = &Kit::new(scale);
    let e = &state.domains.ui.state.exploration;
    let Some(journal) = &e.journal else {
        return Row::new().into();
    };
    // While a change of the picks is reviewed there is no draft to add to.
    let previews = e.preview.is_some();
    let added = !previews
        && journal.save.as_ref().map_or_else(
            || journal.additions.contains(&id),
            |save| save.reviewed.contains(&id),
        );
    let word = match (journal.save.is_some() && !previews, added) {
        (true, true) => "Remove from save",
        (true, false) => "Add to save",
        (false, true) => "Remove addition",
        (false, false) => "Add to review",
    };
    let usable = !previews && e.can_edit() && !e.is_excluded(id);
    let add = action(kit, word)
        .icon(if added { Icon::X } else { Icon::Plus })
        .id(format!("considered-add:{id}"))
        .on_press_maybe(usable.then(|| message(Message::AddConsidered(id))));
    let picked =
        !previews && journal.save.is_none() && journal.additions.contains(&id);
    let own = picked.then(|| card_actions(state, id, scale));
    Column::new()
        .push(add)
        .push(own)
        .spacing(kit.px(space::SMALL))
        .into()
}

/// What can be done with a title that the draft has. A sign has the accent
/// while the draft keeps, takes or changes the title. On the desktop most
/// stand alone, with their full names as hints.
pub fn card_actions(
    state: &State,
    id: MediaID,
    scale: f32,
) -> Element<'_, DomainMessage> {
    let kit = &Kit::new(scale);
    let e = &state.domains.ui.state.exploration;
    let usable = e.can_edit();
    let journal = e.journal.as_ref();
    let couch = state.interface_mode.is_tenfoot();
    let tool = |sign, name: String, sends, usable| {
        step(kit, name, sends, usable).only_icon(sign).quiet()
    };
    if let Some(save) = journal.and_then(|journal| journal.save.as_ref()) {
        let included = save.reviewed.contains(&id);
        let usable = usable && !e.is_excluded(id);
        let sends = Message::SaveMember(id);
        let take = if couch {
            let (sign, word) = if included {
                (Icon::CircleCheck, "Included in save")
            } else {
                (Icon::Circle, "Include in save")
            };
            helper(kit, sign, word, sends, usable)
        } else {
            let title = choice_title(state, id);
            let (sign, name) = if included {
                (Icon::Check, format!("Exclude {title} from this save"))
            } else {
                (Icon::Plus, format!("Include {title} in this save"))
            };
            tool(sign, name, sends, usable)
        };
        return take.on(included).into();
    }
    let kept = e.is_kept(id);
    let keep = Message::Keep(id);
    let refine = step(kit, "Refine", Message::Refine(Some(id)), usable);
    let remove = step(kit, "Remove", Message::Exclude(id), usable && !kept);
    let (keep, refine, remove) = if couch {
        let word = if kept { "Locked" } else { "Lock" };
        let keep = helper(kit, Icon::Lock, word, keep, usable);
        (keep, refine.bare(), remove.bare())
    } else {
        let title = choice_title(state, id);
        let (sign, name) = if kept {
            (Icon::Lock, format!("Unlock {title}"))
        } else {
            (Icon::LockOpen, format!("Lock {title} during refinements"))
        };
        let refine = refine
            .only_icon(Icon::SlidersHorizontal)
            .quiet()
            .named(format!("Refine from {title}"))
            .explained("Refine from this pick");
        let remove = remove
            .only_icon(Icon::X)
            .quiet()
            .named(format!("Remove {title} from draft"))
            .explained(if kept {
                "Unlock to remove"
            } else {
                "Remove from draft"
            });
        (tool(sign, name, keep, usable), refine, remove)
    };
    let keep = keep.on(kept).id(format!("exploration-keep:{id}"));
    let proposal = e.displayed().and_then(|op| op.record.proposal.as_ref());
    let uncertain = proposal.is_some_and(|proposal| {
        let mut choices = proposal.choices.iter();
        proposal.selection_contract_version != Some(5)
            && choices
                .any(|one| one.media_id == id && one.uncertain == Some(true))
    });
    let uncertain = uncertain.then(|| {
        let words = label(kit, "Uncertain fit")
            .size(Type::Small)
            .ink(Ink::Attention);
        row![icon(kit, Icon::TriangleAlert).ink(Ink::Attention), words]
            .spacing(kit.px(6.0))
            .height(kit.px(height::CONTROL))
            .align_y(Alignment::Center)
    });
    let draft = journal.and_then(|journal| journal.draft.as_ref());
    let selects = draft.is_some_and(|draft| {
        matches!(draft.scope, DiscoveryRefinementScope::Selection { .. })
    });
    let select = selects.then(|| {
        let selected = e.is_selected(id);
        let (sign, word) = if selected {
            (Icon::CircleCheck, "Selected")
        } else {
            (Icon::Circle, "Select")
        };
        let usable = usable && !kept;
        helper(kit, sign, word, Message::Select(id), usable).on(selected)
    });
    Row::new()
        .push(keep)
        .push(refine)
        .push(remove)
        .push(uncertain)
        .push(select)
        .spacing(kit.px(space::SMALL))
        .wrap()
        .into()
}
