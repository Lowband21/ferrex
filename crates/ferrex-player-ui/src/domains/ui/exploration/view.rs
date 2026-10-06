use super::{Message, journal::Command, message};
use crate::{
    common::messages::DomainMessage,
    domains::ui::{messages::UiMessage, shell_ui::UiShellMessage},
    state::State,
};
use ferrex_core::api::types::semantic_discovery::{
    DiscoveryRefinementScope, DiscoveryRefinementTarget,
};
use ferrex_model::MediaID;
use iced::{
    Alignment, Border, Color, Element, Length,
    widget::{
        button, checkbox, column, container, row, scrollable, text_input,
    },
};

pub const REFINEMENT_INPUT: &str = "exploration-refinement-input";
pub const SAVE_TITLE_INPUT: &str = "exploration-save-title-input";
pub const QUALITY_INPUT: &str = "exploration-quality-input";
const INK: Color = Color::from_rgb8(10, 17, 23);
const TEAL: Color = Color::from_rgb8(19, 44, 50);
const PLUM: Color = Color::from_rgb8(48, 43, 55);
const WHITE: Color = Color::from_rgb8(242, 242, 235);
const MUTED: Color = Color::from_rgb8(179, 192, 194);
const COPPER: Color = Color::from_rgb8(183, 122, 83);
const FOCUS: Color = Color::from_rgb8(133, 198, 200);
fn input_style(
    theme: &iced::Theme,
    status: text_input::Status,
) -> text_input::Style {
    let mut style = text_input::default(theme, status);
    style.background = INK.into();
    style.value = WHITE;
    style.placeholder = MUTED;
    style.selection = FOCUS.scale_alpha(0.45);
    style.border = Border {
        color: if matches!(status, text_input::Status::Focused { .. }) {
            FOCUS
        } else {
            MUTED.scale_alpha(0.45)
        },
        width: if matches!(status, text_input::Status::Focused { .. }) {
            2.0
        } else {
            1.0
        },
        radius: 4.0.into(),
    };
    style
}
fn check<'a>(checked: bool) -> iced::widget::Checkbox<'a, DomainMessage> {
    checkbox(checked)
        .font(iced::Font::with_name("Inter"))
        .style(|_, status| {
            let (checked, hovered, disabled) = match status {
                checkbox::Status::Active { is_checked } => {
                    (is_checked, false, false)
                }
                checkbox::Status::Hovered { is_checked } => {
                    (is_checked, true, false)
                }
                checkbox::Status::Disabled { is_checked } => {
                    (is_checked, false, true)
                }
            };
            checkbox::Style {
                background: if checked { FOCUS } else { INK }.into(),
                icon_color: INK,
                border: Border {
                    color: if hovered { WHITE } else { MUTED },
                    width: 1.0,
                    radius: 3.0.into(),
                },
                text_color: Some(if disabled {
                    MUTED.scale_alpha(0.6)
                } else {
                    WHITE
                }),
            }
        })
}
fn text<'a>(
    label: impl iced::widget::text::IntoFragment<'a>,
) -> iced::widget::Text<'a> {
    iced::widget::text(label).font(iced::Font::with_name("Inter"))
}
fn action<'a>(
    label: impl Into<String>,
    msg: Message,
    enabled: bool,
    primary: bool,
    scale: f32,
) -> Element<'a, DomainMessage> {
    button(text(label.into()).size(14.0 * scale))
        .padding([7.0 * scale, 10.0 * scale])
        .on_press_maybe(enabled.then(|| message(msg)))
        .style(move |_, status| {
            let hot = matches!(
                status,
                button::Status::Hovered | button::Status::Pressed
            );
            button::Style {
                background: Some(if primary { COPPER } else { TEAL }.into()),
                text_color: if !enabled {
                    MUTED.scale_alpha(0.45)
                } else if primary {
                    INK
                } else {
                    WHITE
                },
                border: Border {
                    color: if hot {
                        FOCUS
                    } else {
                        Color::from_rgb8(56, 80, 90)
                    },
                    width: if hot { 2.0 } else { 1.0 },
                    radius: 4.0.into(),
                },
                ..Default::default()
            }
        })
        .into()
}
fn choice_title(state: &State, id: MediaID) -> String {
    state
        .domains
        .ui
        .state
        .exploration
        .current
        .as_ref()
        .and_then(|op| op.record.proposal.as_ref())
        .and_then(|p| p.choices.iter().find(|c| c.media_id == id))
        .map(|c| c.title.clone())
        .or_else(|| {
            state
                .domains
                .ui
                .state
                .exploration
                .considered_cards
                .get(&id)
                .map(|c| c.title.clone())
        })
        .unwrap_or_else(|| "Title unavailable".into())
}

/// These preferences only affect the next explicitly invoked Discover request.
pub fn controls(
    state: &State,
    scale: f32,
) -> Option<Element<'_, DomainMessage>> {
    let e = &state.domains.ui.state.exploration;
    let journal = e.journal.as_ref()?;
    let enabled = !e.loading
        && !e.blocked
        && e.pending().is_none()
        && e.preview.is_none();
    let experimental =
        enabled && e.pipeline_capabilities.as_ref().is_some_and(|c| c.enabled);
    let super_mode = journal.pipeline.as_ref().is_some_and(|p| matches!(p.selector_profile, ferrex_core::api::types::semantic_discovery::DiscoveryPipelineProfile::Super));
    let astra_mode = journal.pipeline.as_ref().is_some_and(|p| matches!(p.selector_profile, ferrex_core::api::types::semantic_discovery::DiscoveryPipelineProfile::Astra));
    let mut controls = row![
        action(
            "Current",
            Message::Pipeline(0),
            enabled,
            journal.pipeline.is_none(),
            scale
        ),
        action(
            "Evaluate · Super",
            Message::Pipeline(1),
            experimental,
            super_mode,
            scale
        ),
        action(
            "Evaluate · Astra",
            Message::Pipeline(2),
            experimental,
            astra_mode,
            scale
        ),
        text("Titles").size(13.0 * scale).color(MUTED),
        text_input("12", &journal.requested_count)
            .id("discovery-requested-count")
            .style(input_style)
            .size(14.0 * scale)
            .padding(6.0 * scale)
            .width(72.0 * scale)
            .on_input_maybe(
                enabled
                    .then_some(|value| message(Message::RequestedCount(value)))
            ),
    ]
    .spacing(8.0 * scale)
    .align_y(Alignment::Center);
    if let Some(options) = &journal.pipeline {
        controls = controls.push(
            check(options.classifier_enabled)
                .label("Jev")
                .text_size(13.0 * scale)
                .on_toggle_maybe(enabled.then_some(|enabled| {
                    message(Message::Classifier(enabled))
                })),
        );
    }
    Some(
        container(controls.wrap())
            .id("discovery-pipeline-controls")
            .into(),
    )
}

pub fn interpretation(
    state: &State,
    scale: f32,
) -> Option<Element<'_, DomainMessage>> {
    let e = &state.domains.ui.state.exploration;
    let proposal = e.displayed()?.record.proposal.as_ref()?;
    let plan = proposal.query_plan.as_ref().filter(|p| p.version == 1)?;
    let mut content = column![
        row![
            text("Working interpretation")
                .size(15.0 * scale)
                .color(FOCUS),
            action(
                "Edit",
                Message::EditInterpretation,
                e.can_edit(),
                false,
                scale
            )
        ]
        .spacing(12.0 * scale)
        .align_y(Alignment::Center)
    ]
    .spacing(6.0 * scale);
    let constraints = ferrex_player_search::types::describe_discovery_filters(
        &plan.hard_filters,
    );
    if !constraints.is_empty() {
        content = content.push(
            text(constraints.join(" · "))
                .size(14.0 * scale)
                .color(FOCUS),
        );
    }
    for criterion in &plan.semantic_criteria {
        content = content
            .push(text(&criterion.question).size(14.0 * scale).color(MUTED));
    }
    for assumption in &plan.assumptions {
        content = content.push(
            text(&assumption.interpretation)
                .size(14.0 * scale)
                .color(MUTED),
        );
    }
    for conflict in &plan.conflicts {
        content = content.push(text(conflict).size(14.0 * scale).color(COPPER));
    }
    if let Some(evaluation) = &proposal.evaluation {
        content = content.push(
            text(format!(
                "{} evaluated · {} classified · {} inspected for picks",
                evaluation.evaluated_count,
                evaluation.classified_count,
                evaluation.inspected_count
            ))
            .size(13.0 * scale)
            .color(MUTED),
        );
        if !evaluation.complete {
            content = content.push(
                text(
                    evaluation
                        .partial_reason
                        .as_deref()
                        .unwrap_or("Evaluation is incomplete."),
                )
                .size(14.0 * scale)
                .color(COPPER),
            );
        }
    }
    Some(
        container(content)
            .id("discovery-working-interpretation")
            .into(),
    )
}

pub fn considered(
    state: &State,
    scale: f32,
) -> Option<Element<'_, DomainMessage>> {
    let e = &state.domains.ui.state.exploration;
    let journal = e.journal.as_ref()?;
    if !journal.considered_open || !is_showing(state) {
        return None;
    }
    let mut content = column![
        row![
            text("Also considered").size(20.0 * scale).color(WHITE),
            action("Close", Message::CloseConsidered, true, false, scale)
        ]
        .spacing(12.0 * scale)
        .align_y(Alignment::Center)
    ]
    .spacing(10.0 * scale);
    if e.considered_loading {
        content = content.push(
            text("Loading considered titles…")
                .size(14.0 * scale)
                .color(MUTED),
        );
    }
    if let Some(page) = &e.considered {
        content = content.push(
            row![
                text(format!("{} evaluated titles", page.total))
                    .size(13.0 * scale)
                    .color(MUTED),
                action(
                    "Add this page",
                    Message::AddConsideredPage,
                    e.can_edit() && !e.considered_loading,
                    true,
                    scale
                )
            ]
            .spacing(12.0 * scale)
            .align_y(Alignment::Center)
            .wrap(),
        );
        content = content.push(row![action("Relevance", Message::ConsideredSort(ferrex_core::api::types::semantic_discovery::DiscoveryConsideredSort::Relevance), !e.considered_loading, journal.considered_sort == ferrex_core::api::types::semantic_discovery::DiscoveryConsideredSort::Relevance, scale), action("Title", Message::ConsideredSort(ferrex_core::api::types::semantic_discovery::DiscoveryConsideredSort::Title), !e.considered_loading, journal.considered_sort == ferrex_core::api::types::semantic_discovery::DiscoveryConsideredSort::Title, scale), action("Year", Message::ConsideredSort(ferrex_core::api::types::semantic_discovery::DiscoveryConsideredSort::Year), !e.considered_loading, journal.considered_sort == ferrex_core::api::types::semantic_discovery::DiscoveryConsideredSort::Year, scale)].spacing(8.0 * scale).wrap());
        content = content.push(text("A title omitted from the picks may still be a good match. Evidence can be incomplete.").size(13.0 * scale).color(MUTED));
        if page.items.iter().any(|item| {
            item.judgment
                .as_ref()
                .is_some_and(|judgment| !judgment.calibrated)
        }) {
            content = content.push(text("Estimated match scores are advisory; calibration is pending.").size(13.0 * scale).color(MUTED));
        }
        for item in &page.items {
            let id = item.media_id;
            let added = journal.save.as_ref().map_or_else(
                || journal.additions.contains(&id),
                |s| s.reviewed.contains(&id),
            );
            let mut status = vec![];
            if item.classified {
                status.push("classified");
            }
            if item.inspected {
                status.push("inspected for picks");
            }
            if item.selected {
                status.push("model pick");
            }
            if item.uncertain {
                status.push("uncertain fit");
            }
            let probability = item
                .estimated_match_probability
                .filter(|p| p.is_finite() && (0.0..=1.0).contains(p))
                .map(|p| format!("Estimated match: {:.0}% · ", p * 100.0))
                .unwrap_or_default();
            let year = item
                .year
                .map(|y| y.to_string())
                .unwrap_or_else(|| "Year unavailable".into());
            let mut candidate = column![
                row![
                    text(format!("{} · {year}", item.title))
                        .size(16.0 * scale)
                        .color(WHITE)
                        .width(Length::Fill),
                    container(action(
                        if item.selected {
                            "In picks"
                        } else if journal.save.is_some() && added {
                            "Remove from save"
                        } else if journal.save.is_some() {
                            "Add to save"
                        } else if added {
                            "Remove addition"
                        } else {
                            "Add"
                        },
                        Message::AddConsidered(id),
                        e.can_edit()
                            && !item.selected
                            && !journal.excluded.contains(&id),
                        added,
                        scale
                    ))
                    .id(iced::widget::Id::from(format!("considered-add:{id}"))),
                    action(
                        "Inspect",
                        Message::InspectConsidered(id),
                        true,
                        false,
                        scale
                    )
                ]
                .spacing(8.0 * scale)
                .align_y(Alignment::Center)
                .wrap(),
                text(format!("{probability}{}", status.join(" · ")))
                    .size(13.0 * scale)
                    .color(if item.uncertain { COPPER } else { MUTED })
            ]
            .spacing(5.0 * scale);
            if journal.additions.contains(&id) && journal.save.is_none() {
                candidate = candidate.push(card_actions(state, id, scale));
            }
            if e.considered_detail == Some(id) {
                let summary = item
                    .card
                    .as_ref()
                    .and_then(|card| match &card.media {
                        crate::infra::api_types::Media::Movie(movie) => {
                            movie.details.overview.as_deref()
                        }
                        crate::infra::api_types::Media::Series(series) => {
                            series.details.overview.as_deref()
                        }
                        _ => None,
                    })
                    .map(|s| s.chars().take(360).collect::<String>())
                    .unwrap_or_else(|| {
                        "Catalog synopsis unavailable; fit remains uncertain."
                            .into()
                    });
                candidate = candidate
                    .push(text(summary).size(14.0 * scale).color(MUTED));
            }
            content = content.push(
                container(candidate)
                    .id(iced::widget::Id::from(format!(
                        "considered-candidate:{id}"
                    )))
                    .padding([6.0 * scale, 0.0]),
            );
        }
        content = content.push(
            row![
                action(
                    "Previous",
                    Message::PreviousConsidered,
                    !e.considered_loading && !e.considered_history.is_empty(),
                    false,
                    scale
                ),
                action(
                    "Next",
                    Message::BrowseConsidered(page.next_cursor.clone()),
                    !e.considered_loading && page.next_cursor.is_some(),
                    false,
                    scale
                )
            ]
            .spacing(8.0 * scale),
        );
    } else if !e.considered_loading {
        content = content.push(action(
            "Load titles",
            Message::BrowseConsidered(journal.considered_cursor.clone()),
            e.can_edit(),
            false,
            scale,
        ));
    }
    Some(container(content).id("discovery-considered-pool").into())
}
pub fn is_showing(state: &State) -> bool {
    let e = &state.domains.ui.state.exploration;
    state.domains.search.state.discovery.as_ref().map(|p| p.id)
        == e.displayed().map(|op| op.record.proposal_id)
        && e.displayed().is_some()
}

pub fn status(state: &State, scale: f32) -> Option<Element<'_, DomainMessage>> {
    let e = &state.domains.ui.state.exploration;
    if e.current.is_none() && e.pending().is_none() && e.error.is_none() {
        return None;
    }
    let mut content = column![].spacing(8.0 * scale);
    if let Some(error) = &e.error {
        content = content.push(
            text(error)
                .size(14.0 * scale)
                .color(Color::from_rgb8(239, 174, 162)),
        );
    }
    if e.blocked {
        content = content.push(
            row![
                action(
                    "Try restoring again",
                    Message::RetryRestore,
                    true,
                    false,
                    scale
                ),
                action(
                    "Start fresh",
                    Message::DiscardSaved,
                    true,
                    false,
                    scale
                )
            ]
            .spacing(8.0 * scale)
            .wrap(),
        );
    } else if let Some(pending) = e.pending() {
        let label = if pending.cancel_requested {
            "Cancelling…"
        } else {
            match &pending.command {
                Command::Discover(_) => "Finding suggestions…",
                Command::Refine(_) => "Refining…",
                Command::Compare(_) => "Comparing Local…",
                Command::Create(_) => "Saving collection…",
            }
        };
        let mut line = row![
            text(if e.busy {
                label
            } else {
                "Request needs attention"
            })
            .size(14.0 * scale)
            .color(MUTED)
        ]
        .spacing(10.0 * scale)
        .align_y(Alignment::Center);
        if !e.busy {
            line = line.push(action(
                "Check status",
                Message::CheckStatus,
                true,
                false,
                scale,
            ));
            if !pending.cancel_requested {
                line = line.push(action(
                    "Retry request",
                    Message::Retry,
                    true,
                    false,
                    scale,
                ));
            }
        }
        if !matches!(pending.command, Command::Create(_))
            && !pending.cancel_requested
        {
            line = line.push(action(
                "Cancel",
                Message::Cancel,
                true,
                false,
                scale,
            ));
        }
        content = content.push(line.wrap());
    } else if e.preview.is_some() && is_showing(state) {
        content = content.push(
            row![
                text("Review changes").size(16.0 * scale),
                action("Apply", Message::Apply, true, true, scale),
                action("Cancel", Message::Cancel, true, false, scale)
            ]
            .spacing(10.0 * scale)
            .align_y(Alignment::Center),
        );
    } else if e.current.is_some() && !is_showing(state) {
        content = content.push(action(
            if e.preview.is_some() {
                "Review refinement"
            } else {
                "Resume Discover"
            },
            Message::Resume,
            true,
            false,
            scale,
        ));
    }
    if let Some(receipt) = &e.receipt {
        let mut saved = row![
            text(if receipt.collection_available {
                "Live collection saved"
            } else {
                "Collection was saved and is no longer available"
            })
            .size(14.0 * scale)
            .color(FOCUS)
        ]
        .spacing(12.0 * scale)
        .align_y(Alignment::Center);
        if receipt.collection_available {
            saved = saved.push(
                button(text("Open collection").size(14.0 * scale)).on_press(
                    DomainMessage::Ui(UiMessage::Shell(
                        UiShellMessage::ViewCollection(receipt.collection_id),
                    )),
                ),
            );
        }
        content = content.push(saved);
    }
    Some(content.into())
}

pub fn card_actions(
    state: &State,
    id: MediaID,
    scale: f32,
) -> Element<'_, DomainMessage> {
    let e = &state.domains.ui.state.exploration;
    let enabled = e.can_edit();
    let mut actions = row![
        container(action(
            if e.is_kept(id) { "✓ Kept" } else { "Keep" },
            Message::Keep(id),
            enabled,
            e.is_kept(id),
            scale
        ))
        .id(iced::widget::Id::from(format!("exploration-keep:{id}"))),
        action("Refine", Message::Refine(Some(id)), enabled, false, scale),
        action(
            "Exclude",
            Message::Exclude(id),
            enabled && !e.is_kept(id),
            false,
            scale
        ),
    ]
    .spacing(8.0 * scale);
    if e.displayed()
        .and_then(|op| op.record.proposal.as_ref())
        .and_then(|p| p.choices.iter().find(|c| c.media_id == id))
        .is_some_and(|c| c.uncertain == Some(true))
    {
        actions = actions
            .push(text("Uncertain fit").size(13.0 * scale).color(COPPER));
    }
    if e.journal
        .as_ref()
        .and_then(|j| j.draft.as_ref())
        .is_some_and(|d| {
            matches!(d.scope, DiscoveryRefinementScope::Selection { .. })
        })
    {
        actions = actions.push(action(
            if e.is_selected(id) {
                "✓ Selected"
            } else {
                "Select"
            },
            Message::Select(id),
            enabled,
            e.is_selected(id),
            scale,
        ));
    }
    actions.wrap().into()
}

pub fn shelf(state: &State, scale: f32) -> Option<Element<'_, DomainMessage>> {
    if !is_showing(state) {
        return None;
    }
    let e = &state.domains.ui.state.exploration;
    let journal = e.journal.as_ref()?;
    let mut content = column![].spacing(8.0 * scale);
    let mut kept = row![
        text(format!("Kept · {}", journal.keeps.len()))
            .size(15.0 * scale)
            .color(WHITE)
    ]
    .spacing(8.0 * scale)
    .align_y(Alignment::Center);
    for id in &journal.keeps {
        kept = kept.push(action(
            format!("{} ×", choice_title(state, *id)),
            Message::Keep(*id),
            e.can_edit(),
            false,
            scale,
        ));
    }
    if !journal.keeps.is_empty() {
        content = content.push(kept.wrap());
    }
    let mut actions = row![
        action(
            "Refine remaining",
            Message::Refine(None),
            e.can_edit(),
            false,
            scale
        ),
        action(
            "Review & save",
            Message::ReviewSave,
            e.can_edit(),
            true,
            scale
        )
    ]
    .spacing(10.0 * scale);
    if e.current
        .as_ref()
        .and_then(|op| op.record.proposal.as_ref())
        .is_some_and(|p| p.evaluation.is_some())
    {
        actions = actions.push(action(
            "Also considered",
            Message::BrowseConsidered(journal.considered_cursor.clone()),
            e.can_edit() && !e.considered_loading,
            false,
            scale,
        ));
        if !journal.additions.is_empty() {
            actions = actions.push(
                text(format!("{} added", journal.additions.len()))
                    .size(14.0 * scale)
                    .color(FOCUS),
            );
        }
    }
    if e.profiles.iter().any(|p| p.id == "local") {
        actions = actions.push(action(
            "Compare Local",
            Message::CompareLocal,
            e.can_edit(),
            false,
            scale,
        ));
    }
    content = content.push(actions.wrap());
    let current = e
        .current
        .as_ref()
        .and_then(|op| op.record.proposal.as_ref());
    let undoable: Vec<_> = journal
        .excluded
        .iter()
        .filter(|id| {
            current
                .is_some_and(|p| p.choices.iter().any(|c| c.media_id == **id))
                || journal.additions.contains(id)
        })
        .collect();
    if !undoable.is_empty() {
        let mut excluded =
            row![text("Excluded").size(13.0 * scale).color(MUTED)]
                .spacing(8.0 * scale)
                .align_y(Alignment::Center);
        for id in undoable {
            excluded = excluded.push(action(
                format!("Undo · {}", choice_title(state, *id)),
                Message::Exclude(*id),
                e.can_edit(),
                false,
                scale,
            ));
        }
        content = content.push(excluded.wrap());
    }
    Some(
        container(scrollable(content).height(Length::Shrink))
            .max_height(144.0 * scale)
            .padding(12.0 * scale)
            .width(Length::Fill)
            .style(|_| container::Style {
                background: Some(TEAL.into()),
                ..Default::default()
            })
            .into(),
    )
}

/// The quiet H inspector keeps scope and the target beside the actual media.
pub fn inspector(
    state: &State,
    scale: f32,
) -> Option<Element<'_, DomainMessage>> {
    if !is_showing(state) {
        return None;
    }
    let e = &state.domains.ui.state.exploration;
    let journal = e.journal.as_ref()?;
    let enabled = e.can_edit();
    let current = e.current.as_ref()?;
    let choices = &current.record.proposal.as_ref()?.choices;
    let mut content = column![].spacing(12.0 * scale);
    if let Some(save) = &journal.save {
        content = content
            .push(text("New live collection").size(20.0 * scale).color(WHITE));
        content = content.push(
            text_input("Collection name", &save.title)
                .id(SAVE_TITLE_INPUT)
                .style(input_style)
                .size(16.0 * scale)
                .font(iced::Font::with_name("Inter"))
                .padding(9.0 * scale)
                .on_input(|v| message(Message::SaveTitle(v))),
        );
        content = content.push(
            text(format!("{} titles", save.reviewed.len()))
                .size(14.0 * scale)
                .color(MUTED),
        );
        for choice in choices
            .iter()
            .filter(|c| !journal.excluded.contains(&c.media_id))
        {
            let id = choice.media_id;
            let reviewed = save.reviewed.contains(&id);
            content =
                content.push(
                    column![
                        check(reviewed)
                            .label(choice.title.clone())
                            .text_size(14.0 * scale)
                            .on_toggle_maybe(enabled.then_some(move |_| {
                                message(Message::SaveMember(id))
                            })),
                        check(save.pinned.contains(&id))
                            .label("Pin through refreshes")
                            .text_size(13.0 * scale)
                            .on_toggle_maybe((enabled && reviewed).then_some(
                                move |_| message(Message::SavePin(id))
                            )),
                    ]
                    .spacing(5.0 * scale),
                );
        }
        for id in journal.additions.iter().filter(|id| {
            !journal.excluded.contains(id)
                && !choices.iter().any(|choice| choice.media_id == **id)
        }) {
            let id = *id;
            let reviewed = save.reviewed.contains(&id);
            content = content.push(
                column![
                    check(reviewed)
                        .label(format!("{} · added", choice_title(state, id)))
                        .text_size(14.0 * scale)
                        .on_toggle_maybe(enabled.then_some(move |_| message(
                            Message::SaveMember(id)
                        ))),
                    check(save.pinned.contains(&id))
                        .label("Pin through refreshes")
                        .text_size(13.0 * scale)
                        .on_toggle_maybe(
                            (enabled && reviewed).then_some(move |_| message(
                                Message::SavePin(id)
                            ))
                        ),
                ]
                .spacing(5.0 * scale),
            );
        }
        content = content.push(text("Rule").size(15.0 * scale).color(WHITE));
        content = content
            .push(text(&current.rule.prompt).size(14.0 * scale).color(MUTED));
        for label in ferrex_player_search::types::describe_discovery_filters(
            &current.rule.filters,
        ) {
            content = content.push(text(label).size(14.0 * scale).color(FOCUS));
        }
        for steering in &current.rule.steering {
            content = content.push(
                text(&steering.instruction).size(14.0 * scale).color(MUTED),
            );
        }
        content = content.push(
            check(save.automatic)
                .label("Refresh automatically")
                .text_size(14.0 * scale)
                .on_toggle_maybe(
                    (enabled && current.rule.pipeline.is_none())
                        .then_some(|v| message(Message::Automatic(v))),
                ),
        );
        if current.rule.pipeline.is_some() {
            content = content.push(text("Automatic refresh is unavailable for evaluation collections.").size(13.0 * scale).color(MUTED));
        }
        if save.automatic {
            content = content.push(
                row![
                    action(
                        "Daily",
                        Message::Interval(1440),
                        enabled,
                        save.interval_minutes == 1440,
                        scale
                    ),
                    action(
                        "Weekly",
                        Message::Interval(10080),
                        enabled,
                        save.interval_minutes == 10080,
                        scale
                    ),
                ]
                .spacing(8.0 * scale)
                .wrap(),
            );
        }
        if current.rule.use_watch_history {
            content = content.push(text("A live collection needs a discovery made without watch history.").size(14.0 * scale).color(MUTED));
        }
        content = content.push(
            row![
                container(action(
                    "Create collection",
                    Message::Create,
                    enabled
                        && !save.title.trim().is_empty()
                        && !save.reviewed.is_empty()
                        && !current.rule.use_watch_history,
                    true,
                    scale
                ))
                .id("exploration-create"),
                action("Cancel", Message::CloseSave, enabled, false, scale),
            ]
            .spacing(8.0 * scale)
            .wrap(),
        );
    } else if let Some(draft) = &journal.draft {
        content = content.push(text("Refine").size(20.0 * scale).color(WHITE));
        let target_id = match &draft.target {
            DiscoveryRefinementTarget::Results => None,
            DiscoveryRefinementTarget::Title { media_id }
            | DiscoveryRefinementTarget::Quality { media_id, .. } => {
                Some(*media_id)
            }
        };
        if let Some(id) = target_id {
            content = content.push(
                text(choice_title(state, id))
                    .size(16.0 * scale)
                    .color(WHITE),
            );
            content = content.push(
                row![
                    action(
                        "This title",
                        Message::Target(DiscoveryRefinementTarget::Title {
                            media_id: id
                        }),
                        enabled,
                        matches!(
                            draft.target,
                            DiscoveryRefinementTarget::Title { .. }
                        ),
                        scale
                    ),
                    action(
                        "A quality",
                        Message::Target(DiscoveryRefinementTarget::Quality {
                            media_id: id,
                            quality: String::new()
                        }),
                        enabled,
                        matches!(
                            draft.target,
                            DiscoveryRefinementTarget::Quality { .. }
                        ),
                        scale
                    ),
                ]
                .spacing(8.0 * scale)
                .wrap(),
            );
            if let DiscoveryRefinementTarget::Quality { quality, .. } =
                &draft.target
            {
                content = content.push(
                    text_input("Which quality?", quality)
                        .id(QUALITY_INPUT)
                        .font(iced::Font::with_name("Inter"))
                        .style(input_style)
                        .size(15.0 * scale)
                        .padding(9.0 * scale)
                        .on_input(move |quality| {
                            message(Message::Target(
                                DiscoveryRefinementTarget::Quality {
                                    media_id: id,
                                    quality,
                                },
                            ))
                        }),
                );
            }
        } else {
            content = content.push(
                text("Current suggestions").size(16.0 * scale).color(WHITE),
            );
        }
        content = content.push(
            row![
                action(
                    "More like this",
                    Message::Instruction("More like this".into()),
                    enabled,
                    draft.instruction == "More like this",
                    scale
                ),
                action(
                    "Less like this",
                    Message::Instruction("Less like this".into()),
                    enabled,
                    draft.instruction == "Less like this",
                    scale
                ),
            ]
            .spacing(8.0 * scale)
            .wrap(),
        );
        content = content.push(
            text_input("Add a direction…", &draft.instruction)
                .id(REFINEMENT_INPUT)
                .style(input_style)
                .size(15.0 * scale)
                .padding(9.0 * scale)
                .font(iced::Font::with_name("Inter"))
                .on_input(|v| message(Message::Instruction(v)))
                .on_submit(message(Message::SubmitRefinement)),
        );
        let selected =
            matches!(draft.scope, DiscoveryRefinementScope::Selection { .. });
        content = content.push(text("Change").size(14.0 * scale).color(MUTED));
        content = content.push(
            row![
                action(
                    "Remaining",
                    Message::SelectionScope(false),
                    enabled,
                    !selected,
                    scale
                ),
                action(
                    "Selected",
                    Message::SelectionScope(true),
                    enabled,
                    selected,
                    scale
                ),
            ]
            .spacing(8.0 * scale)
            .wrap(),
        );
        if let DiscoveryRefinementScope::Selection { media_ids } = &draft.scope
        {
            for choice in choices {
                let id = choice.media_id;
                content = content.push(
                    check(media_ids.contains(&id))
                        .label(if e.is_excluded(id) {
                            format!("{} · excluded", choice.title)
                        } else {
                            choice.title.clone()
                        })
                        .text_size(14.0 * scale)
                        .on_toggle_maybe(
                            (enabled && !e.is_kept(id)).then_some(move |_| {
                                message(Message::Select(id))
                            }),
                        ),
                );
            }
            for id in journal.additions.iter().filter(|id| {
                !choices.iter().any(|choice| choice.media_id == **id)
            }) {
                let id = *id;
                content = content.push(
                    check(media_ids.contains(&id))
                        .label(format!(
                            "{} · added{}",
                            choice_title(state, id),
                            if e.is_excluded(id) {
                                " · excluded"
                            } else {
                                ""
                            }
                        ))
                        .text_size(14.0 * scale)
                        .on_toggle_maybe(
                            (enabled && !e.is_kept(id)).then_some(move |_| {
                                message(Message::Select(id))
                            }),
                        ),
                );
            }
        }
        if !journal.keeps.is_empty() {
            content = content.push(
                text(format!("{} kept unchanged", journal.keeps.len()))
                    .size(13.0 * scale)
                    .color(FOCUS),
            );
        }
        let has_scope = !matches!(&draft.scope, DiscoveryRefinementScope::Selection { media_ids } if media_ids.is_empty());
        let has_target = !matches!(&draft.target, DiscoveryRefinementTarget::Quality { quality, .. } if quality.trim().is_empty());
        content = content.push(
            row![
                container(action(
                    "Preview",
                    Message::SubmitRefinement,
                    enabled
                        && has_scope
                        && has_target
                        && !draft.instruction.trim().is_empty(),
                    true,
                    scale
                ))
                .id("exploration-preview"),
                action("Cancel", Message::CloseRefine, enabled, false, scale),
            ]
            .spacing(8.0 * scale)
            .wrap(),
        );
    } else {
        return None;
    }
    Some(
        container(scrollable(content).height(Length::Fill))
            .id("exploration-inspector")
            .padding(16.0 * scale)
            .height(Length::Fill)
            .width(Length::Fill)
            .style(|_| container::Style {
                background: Some(PLUM.into()),
                text_color: Some(WHITE),
                border: Border {
                    color: Color::from_rgb8(75, 70, 82),
                    width: 1.0,
                    radius: 6.0.into(),
                },
                ..Default::default()
            })
            .into(),
    )
}
