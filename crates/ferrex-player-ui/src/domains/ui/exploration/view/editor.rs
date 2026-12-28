//! The two forms of a draft: what should change about its picks, and what
//! gets into a collection.
use super::super::{
    current_ids, included_ids,
    journal::{Command, RefinementDraft, SaveDraft},
};
use super::{
    Message, QUALITY_INPUT, REFINEMENT_INPUT, SAVE_TITLE_INPUT, action_key,
    choice_title, input, is_showing, message, step, tool_toggle, turn,
};
use crate::domains::ui::views::components::metadata::{
    explanation, fact, facts,
};
use crate::{
    common::messages::DomainMessage,
    domains::ui::shell_ui::search_keyboard as keyboard, state::State,
};
use ferrex_core::api::types::semantic_discovery::{
    DiscoveryOperation, DiscoveryRefinementScope, DiscoveryRefinementTarget,
};
use ferrex_model::MediaID;
use ferrex_player_kit::{
    Icon, Ink, Kit, Type, action::Action, attention, bar, ends, field, footer,
    icon, label, paint::Paint, press::Press, prose, ruled, scroll, space,
    surface, switch, tip, tone,
};
use iced::{
    Alignment, Element, Length,
    widget::{Column, Row, column, container, responsive, row},
};

/// The form that is open.
#[derive(Clone, Copy)]
enum Open<'a> {
    Save(&'a DiscoveryOperation, &'a SaveDraft),
    Refine(&'a RefinementDraft),
}

fn open(state: &State) -> Option<Open<'_>> {
    if !is_showing(state) {
        return None;
    }
    let e = &state.domains.ui.state.exploration;
    let journal = e.journal.as_ref()?;
    let current = e.current.as_ref()?;
    current.record.proposal.as_ref()?;
    if let Some(save) = &journal.save {
        return Some(Open::Save(current, save));
    }
    journal.draft.as_ref().map(Open::Refine)
}

/// What a form asks, whatever holds it.
struct Form<'a> {
    name: &'static str,
    /// What it is about.
    note: Option<String>,
    lines: Vec<Element<'a, DomainMessage>>,
    leave: Action<'a, DomainMessage>,
    send: Action<'a, DomainMessage>,
}

/// The open form in a panel that takes all the room it is given.
pub fn inspector(
    state: &State,
    scale: f32,
) -> Option<Element<'_, DomainMessage>> {
    let open = open(state)?;
    let kit = Kit::new(scale);
    let couch = state.interface_mode.is_tenfoot();
    let panel = responsive(move |room| {
        let form = match open {
            Open::Save(current, save) => saving(state, &kit, current, save),
            Open::Refine(draft) => refining(state, &kit, draft),
        };
        let panel = form.panel(&kit, room.height);
        if couch {
            // It lies over the page there, without a seam beside it.
            panel.padding(1.0).outline(tone::seam_strong()).into()
        } else {
            panel.into()
        }
    });
    Some(container(panel).id("exploration-inspector").into())
}

/// The form for one title, or for some of them, on the page itself. It takes
/// the place of the input for all of them.
pub(super) fn inline<'a>(
    state: &'a State,
    kit: &Kit,
) -> Option<Element<'a, DomainMessage>> {
    let Open::Refine(draft) = open(state)? else {
        return None;
    };
    let form = refining(state, kit, draft);
    let name = label(kit, form.name).size(Type::Heading).strong();
    let note = form
        .note
        .map(|note| label(kit, note).size(Type::Heading).ink(Ink::Soft).fill());
    let head = Row::new().push(name).push(note).spacing(kit.px(space::GAP));
    let ways = row![
        iced::widget::Space::new().width(Length::Fill),
        form.leave.bare(),
        form.send
    ]
    .spacing(kit.px(space::SMALL));
    let lines = column![head]
        .extend(form.lines)
        .push(ways)
        .spacing(kit.px(16.0));
    Some(lines.into())
}

impl<'a> Form<'a> {
    /// What can be pressed at the end stays in sight. The head gives way when
    /// the keyboard on the screen needs the room.
    fn panel(
        self,
        kit: &Kit,
        height: f32,
    ) -> surface::Surface<'a, DomainMessage> {
        let head = bar(kit, self.name);
        let head = match self.note {
            Some(note) => head.note(note),
            None => head,
        };
        let head = (height >= kit.px(220.0)).then_some(head);
        let lines = Column::with_children(self.lines)
            .spacing(kit.px(16.0))
            .padding(kit.pad(16.0, space::EDGE));
        let lines = scroll(kit, lines)
            .id("exploration-inspector-scroll")
            .height(Length::Fill);
        let form = column![
            Column::new().push(head),
            lines,
            footer(kit, [self.leave, self.send]),
        ];
        let paint = Paint::fill(tone::panel()).text(kit.ink(Ink::Text));
        surface(paint, form).fill()
    }
}

/// The name of a title. It tells when it was not picked but added.
fn named(state: &State, id: MediaID) -> String {
    let e = &state.domains.ui.state.exploration;
    let picks = e
        .current
        .as_ref()
        .and_then(|op| op.record.proposal.as_ref());
    let picked = picks.is_some_and(|picks| {
        picks.choices.iter().any(|choice| choice.media_id == id)
    });
    let title = choice_title(state, id);
    if picked {
        title
    } else {
        format!("{title} · added")
    }
}

/// What gets into the collection, and under which name.
fn saving<'a>(
    state: &'a State,
    kit: &Kit,
    current: &'a DiscoveryOperation,
    save: &'a SaveDraft,
) -> Form<'a> {
    let e = &state.domains.ui.state.exploration;
    let usable = e.can_edit();
    let rule = &current.rule;
    let mut lines: Vec<Element<'a, DomainMessage>> = Vec::new();
    // Whatever keeps it from being saved comes first.
    if rule.use_watch_history {
        let title = "This draft follows your watch history";
        let words = "Build a draft without watch history to save a live \
                     collection.";
        lines.push(attention(kit, title, words).into());
    }
    if save.automatic {
        // Older drafts can have a schedule. The server takes none.
        let manual = Message::Automatic(false);
        let manual =
            step(kit, "Switch to manual refresh", manual, usable).bare();
        let title = "This draft has a schedule";
        let words = "A collection is refreshed by hand.";
        lines.push(attention(kit, title, words).action(manual).into());
    }
    let channel =
        crate::domains::ui::channels::personal_root::returning_channel(state);
    if let Some(channel) = channel {
        let note = format!("For “{channel}”");
        lines.push(facts(kit, [fact(Icon::MonitorPlay, note).primary()]));
    }
    if state.interface_mode.is_tenfoot() {
        lines.push(
            row![
                icon(kit, Icon::Lock).ink(Ink::Soft),
                prose(
                    kit,
                    "Private · Saves to Collections",
                    Type::Small,
                    Ink::Soft
                ),
            ]
            .align_y(Alignment::Center)
            .spacing(kit.px(space::SMALL))
            .into(),
        );
    } else {
        lines.push(facts(
            kit,
            [
                fact(Icon::Lock, "Private"),
                fact(Icon::Layers, "Saves to Collections"),
            ],
        ));
    }
    let name = input(
        state,
        kit,
        SAVE_TITLE_INPUT,
        &save.title,
        "Collection name",
        |name| message(Message::SaveTitle(name)),
        None,
    );
    lines.push(field::named(kit, "Name", name));
    lines.push(candidates(state, kit, save));

    let small = |words: String, ink| prose(kit, words, Type::Small, ink);
    let filters =
        ferrex_player_search::types::describe_discovery_filters(&rule.filters);
    let prompt = rule.prompt.as_str();
    let idea = if state.interface_mode.is_tenfoot() {
        prose(kit, prompt, Type::Body, Ink::Text).into()
    } else {
        explanation(kit, prompt)
    };
    let mut asked = column![idea].spacing(kit.px(space::TINY));
    if !filters.is_empty() {
        asked = asked.push(small(filters.join(" · "), Ink::Live));
    }
    for change in &rule.steering {
        asked = asked.push(small(change.instruction.clone(), Ink::Soft));
    }
    lines.push(field::named(kit, "How titles are chosen", asked));

    let ready = usable
        && !save.title.trim().is_empty()
        && !save.automatic
        && !save.reviewed.is_empty()
        && !rule.use_watch_history;
    let sent = e.pending().filter(|_| e.busy);
    let sent =
        sent.is_some_and(|one| matches!(one.command, Command::Create(_)));
    let create = if channel.is_some() {
        step(kit, "Save & return", Message::Create, ready)
            .icon(Icon::Check)
            .explained("Save privately and return to the channel")
    } else if state.interface_mode.is_tenfoot() {
        step(kit, "Create collection", Message::Create, ready)
    } else {
        step(kit, "Save", Message::Create, ready)
            .icon(Icon::Check)
            .explained("Save private collection")
    };
    Form {
        name: "Save collection",
        note: None,
        lines,
        leave: step(kit, "Cancel", Message::CloseSave, usable),
        send: create.lead().busy(sent).id("exploration-create"),
    }
}

/// The titles that can get into the collection, and for each whether it stays
/// there for good.
fn candidates<'a>(
    state: &'a State,
    kit: &Kit,
    save: &SaveDraft,
) -> Element<'a, DomainMessage> {
    let e = &state.domains.ui.state.exploration;
    let usable = e.can_edit();
    let mut rows = Column::new();
    let mut all = 0;
    for id in included_ids(e) {
        let included = save.reviewed.contains(&id);
        let (takes, keeps) = (Message::SaveMember(id), Message::SavePin(id));
        let take = format!("save-choice:{}", action_key(&takes, ""));
        let keep = format!("save-pin:{}", action_key(&keeps, ""));
        let title = named(state, id);
        let pinned = save.pinned.contains(&id);
        let pin = if pinned {
            format!("Unpin {title}")
        } else {
            format!("Pin {title} through refreshes")
        };
        let turned = message(takes);
        let take = switch(kit, included, move |_| turned.clone())
            .named(title)
            .id(take)
            .disabled(!usable);
        let keep = if state.interface_mode.is_tenfoot() {
            let keep = turn(kit, "Pin", pinned, keeps, usable && included)
                .named(pin.clone())
                .id(keep);
            tip(kit, keep, pin).into()
        } else {
            tool_toggle(
                kit,
                keep,
                pin,
                Icon::Pin,
                pinned,
                keeps,
                usable && included,
            )
        };
        let line = ends(take, keep).gap(kit.px(space::GAP)).keep(kit.px(120.0));
        let line = ruled(kit, line).padding(kit.pad(3.0, space::GAP));
        rows = rows.push(if all == 0 { line.first() } else { line });
        all += 1;
    }
    let (count, ink) = match save.reviewed.len() {
        0 => ("None included".to_owned(), Ink::Attention),
        count => (format!("{count} of {all}"), Ink::Soft),
    };
    let small = |words: String| label(kit, words).size(Type::Small);
    let head = ends(
        small("Titles".to_owned()).ink(Ink::Soft).fill(),
        small(count).ink(ink),
    );
    let words = "Pinned titles stay after a refresh.";
    let rows = surface(Paint::none(), rows)
        .width(Length::Fill)
        .padding(1.0)
        .outline(tone::seam());
    column![
        head,
        if state.interface_mode.is_tenfoot() {
            prose(kit, words, Type::Small, Ink::Dim).into()
        } else {
            facts(kit, [fact(Icon::Pin, words)])
        },
        Column::new().push((all > 0).then_some(rows)),
    ]
    .spacing(kit.px(6.0))
    .into()
}

/// One of two, chosen with a press.
fn either<'a>(
    kit: &Kit,
    one: Press<'a, DomainMessage>,
    other: Press<'a, DomainMessage>,
) -> Element<'a, DomainMessage> {
    row![one, other].spacing(kit.px(space::SMALL)).wrap().into()
}

/// What should change, about which title, and which others may go for it.
fn refining<'a>(
    state: &'a State,
    kit: &Kit,
    draft: &'a RefinementDraft,
) -> Form<'a> {
    let e = &state.domains.ui.state.exploration;
    let usable = e.can_edit();
    let mut lines: Vec<Element<'a, DomainMessage>> = Vec::new();
    let (about, quality) = match &draft.target {
        DiscoveryRefinementTarget::Results => (None, None),
        DiscoveryRefinementTarget::Title { media_id } => {
            (Some(*media_id), None)
        }
        DiscoveryRefinementTarget::Quality { media_id, quality } => {
            (Some(*media_id), Some(quality.as_str()))
        }
    };
    if let Some(media_id) = about {
        let whole = DiscoveryRefinementTarget::Title { media_id };
        let whole = turn(
            kit,
            "This title",
            quality.is_none(),
            Message::Target(whole),
            usable,
        );
        let of = move |quality: String| {
            Message::Target(DiscoveryRefinementTarget::Quality {
                media_id,
                quality,
            })
        };
        let part = turn(
            kit,
            "A quality",
            quality.is_some(),
            // Another press on it keeps what was typed.
            of(quality.unwrap_or_default().to_owned()),
            usable,
        )
        .id("exploration:refine-quality");
        let typed = quality.map(|quality| {
            input(
                state,
                kit,
                QUALITY_INPUT,
                quality,
                "Which quality?",
                move |quality| message(of(quality)),
                None,
            )
        });
        let choice = column![either(kit, whole, part)]
            .push(typed)
            .spacing(kit.px(space::SMALL));
        lines.push(field::named(kit, "Start from", choice));
    }

    let words = draft.instruction.as_str();
    let [more, less] = ["More like this", "Less like this"].map(|word| {
        let sends = Message::Instruction(word.to_owned());
        turn(kit, word, words == word, sends, usable)
    });
    // Whoever presses Enter in the empty input with the remote needs the
    // keyboard. As soon as there is something to send, Enter sends it.
    let enter = if words.trim().is_empty() {
        keyboard::capture(state, keyboard::Field::Instruction)
            .map(|token| keyboard::message(keyboard::Message::Open(token)))
    } else {
        Some(message(Message::SubmitRefinement))
    };
    let typed = input(
        state,
        kit,
        REFINEMENT_INPUT,
        words,
        "Say it in your own words",
        |words| message(Message::Instruction(words)),
        enter,
    );
    let change =
        column![either(kit, more, less), typed].spacing(kit.px(space::SMALL));
    lines.push(field::named(kit, "What should change?", change));
    lines.push(scope(state, kit, draft));

    let scoped = !matches!(
        &draft.scope,
        DiscoveryRefinementScope::Selection { media_ids }
            if media_ids.is_empty()
    );
    let ready = usable
        && scoped
        && quality.is_none_or(|quality| !quality.trim().is_empty())
        && !words.trim().is_empty();
    let note = about.map_or_else(
        || "Current picks".to_owned(),
        |media_id| choice_title(state, media_id),
    );
    let preview = step(kit, "Preview", Message::SubmitRefinement, ready);
    // The same change that stopped is tried again above.
    let preview = if e.failed_leads() {
        preview
    } else {
        preview.lead()
    };
    Form {
        name: "Refine",
        note: Some(note),
        lines,
        leave: step(kit, "Cancel", Message::CloseRefine, usable),
        send: preview.id("exploration-preview"),
    }
}

/// Which of the picks may go for others.
fn scope<'a>(
    state: &'a State,
    kit: &Kit,
    draft: &'a RefinementDraft,
) -> Element<'a, DomainMessage> {
    let e = &state.domains.ui.state.exploration;
    let usable = e.can_edit();
    let selected = match &draft.scope {
        DiscoveryRefinementScope::Selection { media_ids } => Some(media_ids),
        DiscoveryRefinementScope::Remaining => None,
    };
    let sends = Message::SelectionScope;
    let rest = turn(kit, "Remaining", selected.is_none(), sends(false), usable);
    let some = turn(kit, "Selected", selected.is_some(), sends(true), usable);
    let kept = e.journal.as_ref().map_or(0, |journal| journal.keeps.len());
    let words = match (selected.is_some(), kept) {
        (true, 0) => Some("Select the titles that may change.".to_owned()),
        (true, _) => {
            let words = "Select the titles that may change. Locked ones \
                         stay as they are.";
            Some(words.to_owned())
        }
        (false, 0) => None,
        (false, 1) => Some("The locked title stays as it is.".to_owned()),
        (false, kept) => {
            Some(format!("The {kept} locked titles stay as they are."))
        }
    };
    let words = words.map(|words| prose(kit, words, Type::Small, Ink::Dim));
    let titles = selected.map(|selected| {
        // One that was removed can be replaced as well.
        let titles = current_ids(e).into_iter().map(|id| {
            let mut words = named(state, id);
            if e.is_excluded(id) {
                words.push_str(" · removed");
            }
            let sends = Message::Select(id);
            let key = format!("refine-choice:{}", action_key(&sends, ""));
            let usable = usable && !e.is_kept(id);
            let one = turn(kit, words, selected.contains(&id), sends, usable);
            Element::from(one.id(key))
        });
        Row::with_children(titles)
            .spacing(kit.px(space::SMALL))
            .wrap()
    });
    let content = column![either(kit, rest, some)]
        .push(words)
        .push(titles)
        .spacing(kit.px(space::SMALL));
    field::named(kit, "Which picks may change", content)
}
