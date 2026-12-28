use super::*;
use crate::domains::ui::views::components::metadata::{
    explanation, fact, facts,
};
use ferrex_player_kit::{
    Icon, Ink, Type, action as button, action::Action as Button, bar, icon,
    label, notice::working, paint::Paint, prose, ruled, scroll, segments,
    space, surface, tone,
};
use iced::{
    Alignment, Element, Length,
    widget::{Column, column, container, row},
};
use visual::Context;

fn action(value: Action) -> Message {
    Message::Builder(value)
}

fn control(
    c: Context<'_>,
    hint: &'static str,
    value: Action,
) -> Button<'static, Message> {
    let kit = c.root.domains.ui.state.size_provider.kit();
    button(&kit, hint).id(value.id()).on_press(action(value))
}

#[derive(Clone, Copy)]
enum Entry {
    Idea,
    Answer,
    Search,
    Description,
}

// Keep the same focus target as the viewer moves from idea to question to
// search. The button at the edge of the field always does what Enter does.
fn entry<'a>(
    c: Context<'a>,
    hint: &'static str,
    value: &'a str,
    entry: Entry,
    valid: bool,
) -> Element<'a, Message> {
    let (submit, name, mark) = match entry {
        Entry::Idea => (Action::Submit, "Build draft", Icon::ArrowRight),
        Entry::Answer => (Action::Submit, "Send answer", Icon::ArrowRight),
        Entry::Search => (Action::Find, "Search", Icon::Search),
        Entry::Description => (
            Action::BuildCollection,
            "Build collection",
            Icon::ArrowRight,
        ),
    };
    let kit = c.root.domains.ui.state.size_provider.kit();
    let mut input = ferrex_player_kit::field::text(&kit, value)
        .large()
        .placeholder(hint)
        .id(super::super::focus_id(&FocusKey::Builder))
        .on_input(|text| action(Action::Input(text)));
    if valid {
        input = input.on_submit(action(submit.clone()));
    }
    let mut line = row![input]
        .spacing(kit.px(space::SMALL))
        .align_y(Alignment::Center);
    if matches!(entry, Entry::Idea) && !value.is_empty() {
        line = line.push(
            control(c, "Clear idea", Action::Clear)
                .only_icon(Icon::X)
                .quiet(),
        );
    }
    line.push(
        control(c, name, submit)
            .only_icon(mark)
            .lead()
            .disabled(!valid)
            .explained(format!("{name} · Enter")),
    )
    .into()
}

/// Match the collection builder's example rows. Let questions and names
/// wrap so a choice never loses the part that distinguishes it.
fn options<'a>(
    c: Context<'a>,
    heading: Option<&'static str>,
    mark: Icon,
    rows: impl IntoIterator<Item = (&'a str, Option<&'a str>, Action)>,
) -> Element<'a, Message> {
    let kit = c.root.domains.ui.state.size_provider.kit();
    let mut choices = Column::new();
    if let Some(title) = heading {
        choices = choices.push(bar(&kit, title));
    }
    for (index, (title, subtitle, intent)) in rows.into_iter().enumerate() {
        let words = column![prose(&kit, title, Type::Body, Ink::Text)]
            .push(
                subtitle.map(|line| prose(&kit, line, Type::Small, Ink::Soft)),
            )
            .width(Length::Fill)
            .spacing(kit.px(space::TINY));
        let sign = if matches!(intent, Action::Defaults) {
            icon(&kit, Icon::Sparkles).ink(Ink::Live)
        } else {
            icon(&kit, mark).ink(Ink::Dim)
        };
        let content = row![words, sign]
            .align_y(Alignment::Center)
            .spacing(kit.px(space::GAP));
        let line = ruled(&kit, content)
            .padding(kit.pad(space::GAP, space::EDGE))
            .id(intent.id())
            .on_press(action(intent));
        choices = choices.push(if index == 0 { line.first() } else { line });
    }
    surface(Paint::fill(tone::panel()), choices)
        .width(Length::Fill)
        .padding(1.0)
        .outline(tone::seam_strong())
        .into()
}

fn idea<'a>(c: Context<'a>, builder: &'a Builder) -> Column<'a, Message> {
    let value = builder.prompt.trim();
    let valid = !value.is_empty() && value.len() <= MAX_PROMPT_BYTES;
    let mut form = column![
        c.label("What would you like to watch?", 24.),
        entry(
            c,
            "Describe a mood, shows or a schedule",
            &builder.prompt,
            Entry::Idea,
            valid
        ),
    ]
    .spacing(c.scale(12.));
    if value.len() > MAX_PROMPT_BYTES {
        form = form.push(c.label("Shorten the idea to continue.", 15.));
    }
    let kit = c.root.domains.ui.state.size_provider.kit();
    form.push(facts(
        &kit,
        [
            fact(Icon::EyeOff, "Watch history stays out of this request"),
            fact(Icon::CircleCheck, "Review before saving"),
        ],
    ))
    .push(iced::widget::Space::new().height(c.scale(6.)))
    .push(options(
        c,
        Some("Try an idea"),
        Icon::ArrowUpLeft,
        IDEAS
            .iter()
            .enumerate()
            .map(|(index, &example)| (example, None, Action::Example(index))),
    ))
}

fn question<'a>(
    c: Context<'a>,
    builder: &'a Builder,
    q: &'a Question,
) -> Column<'a, Message> {
    let kit = c.root.domains.ui.state.size_provider.kit();
    let mut form = column![
        row![
            explanation(&kit, builder.prompt.trim()),
            control(c, "Edit channel idea", Action::Edit)
                .only_icon(Icon::Pencil)
                .quiet(),
        ]
        .align_y(Alignment::Center)
        .spacing(c.scale(10.))
    ]
    .spacing(c.scale(12.));
    for item in &builder.answers {
        form = form.push(
            column![
                prose(&kit, item.question.as_str(), Type::Small, Ink::Soft),
                facts(&kit, [fact(Icon::Check, &item.answer).primary()]),
            ]
            .spacing(kit.px(space::TINY)),
        );
    }
    form = form.push(c.label(&q.question, 23.));
    let choices = q
        .choices
        .iter()
        .enumerate()
        .map(|(index, choice)| {
            (choice.as_str(), None, Action::Choice(q.id, index))
        })
        .chain(std::iter::once(("Choose for me", None, Action::Defaults)));
    form = form.push(options(c, None, Icon::ChevronRight, choices));
    let value = q.typed.trim();
    let valid = !value.is_empty() && value.len() <= MAX_ANSWER_BYTES;
    form = form.push(entry(
        c,
        "Or type your own answer",
        &q.typed,
        Entry::Answer,
        valid,
    ));
    if value.len() > MAX_ANSWER_BYTES {
        form = form.push(c.label("Shorten your answer to continue.", 15.));
    }
    form
}

fn schedule<'a>(
    c: Context<'a>,
    state: &PersonalState,
    plan: &Plan,
) -> Element<'a, Message> {
    use ferrex_core::api::types::channels::{
        CaughtUpBehavior, CollectionProcessing, IndependentStart,
    };
    let kit = c.root.domains.ui.state.size_provider.kit();
    let details = match &plan.destination {
        Destination::Lineup { max_entries, .. } => {
            let count = if *max_entries == 1 {
                "One title".to_owned()
            } else {
                format!("Up to {max_entries} titles")
            };
            column![facts(
                &kit,
                [
                    fact(Icon::ListVideo, count).primary(),
                    fact(Icon::CircleStop, "Play once and stop"),
                ]
            )]
        }
        Destination::Personal { draft, remaining } => {
            let source = remaining.front().expect("source pending");
            let count = draft.sources.len() + remaining.len();
            let mut turns = Vec::new();
            if count > 1 {
                let position =
                    format!("Source {} of {count}", draft.sources.len() + 1);
                turns.push(fact(Icon::Layers, position).active());
                turns.push(visual::order_fact(draft.source_order));
            }
            if let Some(size) = state
                .limits
                .as_ref()
                .and_then(|limits| draft.turn_size(limits).ok())
            {
                turns.push(visual::turn_fact(size).primary());
            }
            if !matches!(source.idea, SourceIdea::Series { .. }) {
                let rotation = match source.collection_processing {
                    CollectionProcessing::AfterEpisode => "Rotate each episode",
                    CollectionProcessing::AfterTurn => "Rotate each turn",
                    CollectionProcessing::AfterSeries => "Finish each series",
                };
                turns.push(fact(Icon::RefreshCw, rotation));
            }
            let mut rules = match source.independent_start {
                None => vec![visual::progress_fact(Progress::Ordinary)],
                Some(start) => {
                    let point = match start {
                        IndependentStart::Beginning => "Start at episode one",
                        IndependentStart::FromOrdinary => {
                            "Resume from your place"
                        }
                    };
                    vec![
                        fact(Icon::Play, point),
                        visual::progress_fact(Progress::Independent),
                    ]
                }
            };
            rules.push(match source.caught_up {
                CaughtUpBehavior::Repeat => fact(Icon::Repeat, "Repeat"),
                CaughtUpBehavior::Wait => {
                    fact(Icon::Hourglass, "Wait for new releases")
                }
            });
            column![facts(&kit, turns), facts(&kit, rules)]
        }
    };
    surface(Paint::fill(tone::panel()), details.spacing(c.scale(8.)))
        .width(Length::Fill)
        .padding(c.scale(16.))
        .outline(tone::seam_strong())
        .into()
}

fn source<'a>(
    c: Context<'a>,
    state: &'a PersonalState,
    plan: &'a Plan,
) -> Column<'a, Message> {
    let kit = c.root.domains.ui.state.size_provider.kit();
    let searching = state.reads.in_flight(&ReadTarget::FindSource);
    let mut body = column![
        c.label(plan.destination.title(), 24.),
        schedule(c, state, plan),
    ]
    .spacing(c.scale(16.));
    let idea = plan.destination.idea();
    let series = matches!(idea, SourceIdea::Series { .. });
    let original_saved = matches!(idea, SourceIdea::SavedCollection { .. });
    let saved = plan.tab() == Some(PickerTab::Collections);
    let mut head = row![
        icon(&kit, if series { Icon::Tv } else { Icon::Layers }).ink(Ink::Live),
        c.label(if series { "Series" } else { "Collection" }, 19.),
    ]
    .align_y(Alignment::Center)
    .spacing(kit.px(space::GAP));
    if !series {
        let tabs = segments(
            &kit,
            [(false, "New"), (true, "Saved")],
            &saved,
            move |saved| {
                action(if saved {
                    Action::SavedInstead
                } else if original_saved {
                    Action::EditCollection
                } else {
                    Action::NewInstead
                })
            },
        )
        .id("channel-builder-collection-mode")
        .disabled(searching);
        head = head.push(tabs);
    }
    if plan.can_skip() {
        head = head
            .push(iced::widget::Space::new().width(Length::Fill))
            .push(
                control(c, "Skip", Action::Skip)
                    .icon(Icon::SkipForward)
                    .bare()
                    .disabled(searching)
                    .explained("Skip this source"),
            );
    }
    body = body.push(head.wrap());
    if searching {
        let status = if plan.search.query.trim().is_empty() {
            "Loading collections…".to_owned()
        } else {
            format!("Looking for “{}”…", plan.search.query)
        };
        return body.push(
            row![
                working(&kit),
                c.muted(status, 16.).width(Length::Fill),
                control(c, "Cancel search", Action::Cancel)
                    .only_icon(Icon::X)
                    .quiet(),
            ]
            .spacing(kit.px(space::GAP))
            .align_y(Alignment::Center),
        );
    }
    if plan.tab().is_some() {
        let search = &plan.search;
        let hint = if series {
            "Series title"
        } else {
            "Collection name"
        };
        if search.query.trim() != idea.title().trim() {
            body = body.push(explanation(
                &kit,
                format!("Choose a match for “{}”", idea.title()),
            ));
        }
        body = body.push(entry(
            c,
            hint,
            &search.query,
            Entry::Search,
            !series || !search.query.trim().is_empty(),
        ));
        if search.page.loaded && search.page.items.is_empty() {
            body = body.push(c.muted(
                if search.page.cursor.is_some() {
                    "No matches yet. Show more or try a different title."
                } else {
                    "No matches. Try a different title."
                },
                15.,
            ));
        }
        if !search.page.items.is_empty() {
            body = body.push(options(
                c,
                None,
                if series { Icon::Tv } else { Icon::Layers },
                search.page.items.iter().enumerate().map(|(index, item)| {
                    (
                        item.title.as_str(),
                        item.subtitle.as_deref(),
                        Action::Pick(search.page.generation, index),
                    )
                }),
            ));
        }
        if search.page.cursor.is_some() {
            body = body.push(
                control(c, "More", Action::More)
                    .icon(Icon::ChevronDown)
                    .bare(),
            );
        }
    } else if let SourceIdea::BuildCollection { title, prompt, .. } = idea {
        let target = plan.collection_count().map(|n| {
            let count = if n == 1 {
                "1 title".into()
            } else {
                format!("{n} titles")
            };
            facts(&kit, [fact(Icon::List, count)])
        });
        if let Some((_, saved)) =
            plan.collection.as_ref().and_then(|h| h.saved.as_ref())
        {
            return body.push(
                row![
                    icon(&kit, Icon::Check).ink(Ink::Live),
                    c.label(saved, 17.).width(Length::Fill),
                    control(c, "Use", Action::UseSaved)
                        .icon(Icon::Plus)
                        .lead()
                        .explained("Use saved collection"),
                ]
                .align_y(Alignment::Center)
                .spacing(kit.px(space::GAP)),
            );
        }
        let valid = state.builder.collection_prompt().is_some();
        let editing = plan.search.editing_prompt && plan.collection.is_none();
        let mut name = row![c.label(title, 19.).width(Length::Fill)]
            .push(target)
            .align_y(Alignment::Center)
            .spacing(kit.px(space::GAP));
        if !editing && plan.collection.is_none() {
            name = name.push(
                control(c, "Edit description", Action::EditCollection)
                    .only_icon(Icon::Pencil)
                    .quiet(),
            );
        }
        let mut card = column![name].spacing(kit.px(space::GAP));
        if editing {
            card = card.push(entry(
                c,
                "Which titles should be included?",
                prompt,
                Entry::Description,
                valid,
            ));
            if prompt.len() > MAX_PROMPT_BYTES {
                card = card
                    .push(c.label("Shorten the description to continue.", 15.));
            }
        } else {
            card = card.push(explanation(&kit, prompt));
        }
        let mut foot = row![
            icon(&kit, Icon::Lock).ink(Ink::Soft),
            c.muted("Review the picks before saving privately.", 15.)
                .width(Length::Fill),
        ]
        .align_y(Alignment::Center)
        .spacing(kit.px(space::SMALL));
        if !editing {
            let (word, mark) = if plan.collection.is_some() {
                ("Resume", Icon::ArrowRight)
            } else {
                ("Build", Icon::Sparkles)
            };
            foot = foot.push(
                control(c, word, Action::BuildCollection)
                    .icon(mark)
                    .lead()
                    .disabled(!valid)
                    .explained(format!("{word} collection")),
            );
        }
        body = body.push(
            surface(Paint::fill(tone::panel()), card.push(foot))
                .padding(kit.px(space::EDGE))
                .width(Length::Fill)
                .outline(tone::seam_strong()),
        );
    }
    body
}

pub(in super::super) fn view<'a>(
    state: &'a PersonalState,
    c: Context<'a>,
) -> Element<'a, Message> {
    let p = c.palette;
    let builder = &state.builder;
    let kit = c.root.domains.ui.state.size_provider.kit();
    let mut header = row![
        button(&kit, "Back to channels")
            .only_icon(Icon::ArrowLeft)
            .quiet()
            .id(super::super::action_id(&Message::Back))
            .on_press(Message::Back),
        label(&kit, "Build a channel")
            .size(Type::Statement)
            .strong()
            .fill(),
    ]
    .align_y(Alignment::Center)
    .spacing(c.scale(12.));
    if builder.plan.is_some() {
        header = header.push(
            control(c, "Edit idea", Action::Edit)
                .bare()
                .icon(Icon::Pencil)
                .explained("Edit channel idea")
                .disabled(state.reads.in_flight(&ReadTarget::FindSource)),
        );
    }
    let mut body = column![header].width(Length::Fill).spacing(c.scale(22.));
    if let Some(error) = builder.error.as_ref().or(state.error.as_ref()) {
        body = body.push(c.label(error, 16.).color(p.accent));
    }
    let form = if builder.pending.is_some() {
        column![
            row![working(&kit), c.label("Planning your channel…", 21.).width(Length::Fill),
                control(c, "Cancel", Action::Cancel).icon(Icon::X).bare()]
                .align_y(Alignment::Center)
                .spacing(kit.px(space::GAP)),
            c.muted(builder.prompt.trim(), 16.),
            explanation(&kit, "The first suggestion can take a minute or more. Cancel keeps your answers."),
        ]
        .spacing(c.scale(16.))
    } else if let Some(plan) = &builder.plan {
        source(c, state, plan)
    } else if let Some(q) = &builder.question {
        question(c, builder, q)
    } else {
        idea(c, builder)
    };
    let content = container(body.push(form))
        .max_width(c.scale(760.))
        .width(Length::Fill);
    container(
        scroll(
            &kit,
            container(content).padding(c.inset()).center_x(Length::Fill),
        )
        .id("channel-builder-scroll")
        .height(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .style(move |_| c.page())
    .into()
}
