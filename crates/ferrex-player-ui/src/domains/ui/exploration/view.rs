use super::{Message, discovery_label, journal::Command, message};
mod inline;
mod progress;
pub mod why;
use crate::{
    common::messages::DomainMessage, domains::ui::shell_ui::UiShellMessage,
    state::State,
};
use ferrex_core::api::types::semantic_discovery::{
    DiscoveryComparisonProfile, DiscoveryFailureStage,
    DiscoveryPipelineProfile, DiscoveryRefinementScope,
    DiscoveryRefinementTarget,
};
use ferrex_model::MediaID;
use iced::{
    Alignment, Border, Color, Element, Length,
    widget::{
        button, checkbox, column, container, row, scrollable, text_input,
    },
};
pub use inline::inline_review;

pub const REFINEMENT_INPUT: &str = "exploration-refinement-input";
pub const SAVE_TITLE_INPUT: &str = "exploration-save-title-input";
pub const QUALITY_INPUT: &str = "exploration-quality-input";

pub(crate) fn keyboard_value(
    state: &State,
    field: crate::domains::ui::shell_ui::search_keyboard::Field,
) -> Option<&str> {
    use crate::domains::ui::shell_ui::search_keyboard::Field;
    let e = &state.domains.ui.state.exploration;
    let journal = e.journal.as_ref()?;
    if field == Field::FailedPrompt {
        return e
            .failed_actions_ready()
            .then(|| journal.failed_attempt.as_ref()?.edited_prompt.as_deref())
            .flatten();
    }
    if !is_showing(state) || !e.can_edit() {
        return None;
    }
    match field {
        Field::Instruction => Some(&journal.draft.as_ref()?.instruction),
        Field::Quality => match &journal.draft.as_ref()?.target {
            DiscoveryRefinementTarget::Quality { quality, .. } => Some(quality),
            _ => None,
        },
        Field::SaveTitle => Some(&journal.save.as_ref()?.title),
        _ => None,
    }
}
const INK: Color = Color::from_rgb8(10, 17, 23);
const TEAL: Color = Color::from_rgb8(19, 44, 50);
const PLUM: Color = Color::from_rgb8(48, 43, 55);
const WHITE: Color = Color::from_rgb8(242, 242, 235);
const MUTED: Color = Color::from_rgb8(179, 192, 194);
const COPPER: Color = Color::from_rgb8(183, 122, 83);
const FOCUS: Color = Color::from_rgb8(133, 198, 200);
fn failure_phase(stage: DiscoveryFailureStage) -> &'static str {
    match stage {
        DiscoveryFailureStage::Planning => "Interpreting your request",
        DiscoveryFailureStage::Research => "Researching candidate titles",
        DiscoveryFailureStage::Classification => "Checking candidate evidence",
        DiscoveryFailureStage::Selection => "Choosing titles",
        DiscoveryFailureStage::Execution => "Building the draft",
    }
}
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
fn action_key(message: &Message, label: &str) -> String {
    let key = match message {
        Message::Keep(id) => format!("keep:{id}"),
        Message::Exclude(id) => format!("exclude:{id}"),
        Message::Select(id) => format!("select:{id}"),
        Message::SaveMember(id) => format!("save-member:{id}"),
        Message::SavePin(id) => format!("save-pin:{id}"),
        Message::Refine(Some(id)) => format!("refine:{id}"),
        Message::Refine(None) => "refine-remaining".into(),
        Message::AddConsidered(id) => format!("add-considered:{id}"),
        Message::InspectConsidered(id) => format!("inspect-considered:{id}"),
        Message::Target(target) => format!(
            "target:{}",
            ferrex_core::application::lab_selection::canonical_hash(target)
                .unwrap_or_default()
        ),
        Message::ConsideredSort(order) => format!("considered-sort:{order:?}"),
        Message::SelectionScope(value) => format!("selection-scope:{value}"),
        Message::BrowseConsidered(cursor) => {
            use sha2::Digest;
            format!(
                "considered-page:{:x}",
                sha2::Sha256::digest(cursor.as_deref().unwrap_or_default())
            )
        }
        Message::ReviewSave => "review-save".into(),
        Message::Create => "create".into(),
        Message::SubmitRefinement => "submit-refinement".into(),
        Message::Apply => "apply".into(),
        Message::Cancel => "cancel".into(),
        Message::CloseRefine => "close-refine".into(),
        Message::CloseSave => "close-save".into(),
        Message::Continue => "continue".into(),
        Message::Resume => "resume".into(),
        Message::CheckStatus => "check-status".into(),
        Message::Retry => "retry".into(),
        Message::CheckFailed => "check-failed".into(),
        Message::RetryFailed => "retry-failed".into(),
        Message::RetryFailedWithPrimary => "retry-failed-primary".into(),
        Message::EditFailed => "edit-failed".into(),
        Message::SubmitEditedFailed => "submit-edited-failed".into(),
        Message::CancelFailedEdit => "cancel-failed-edit".into(),
        Message::FailureDetails => "failure-details".into(),
        Message::RetryRestore => "retry-restore".into(),
        Message::EditInterpretation => "edit-interpretation".into(),
        Message::Start => "start".into(),
        Message::BuildOptions => "build-options".into(),
        Message::DiscoverPrimary => "discover-primary".into(),
        Message::CompareLocal => "compare-local".into(),
        Message::CompareHosted => "compare-hosted".into(),
        Message::AddConsideredPage => "add-considered-page".into(),
        Message::PreviousConsidered => "previous-considered".into(),
        Message::CloseConsidered => "close-considered".into(),
        Message::RefreshModels => "refresh-models".into(),
        _ => format!("control:{label}:{:?}", std::mem::discriminant(message)),
    };
    format!("exploration:{key}")
}
fn action<'a>(
    label: impl Into<String>,
    msg: Message,
    enabled: bool,
    primary: bool,
    scale: f32,
) -> Element<'a, DomainMessage> {
    let label = label.into();
    let id = action_key(&msg, &label);
    action_named(label, msg, enabled, primary, scale, id)
}
fn native_choice<'a>(
    control: impl Into<Element<'a, DomainMessage>>,
    msg: Message,
    enabled: bool,
    role: &str,
    scale: f32,
) -> Element<'a, DomainMessage> {
    if enabled {
        let id = format!("{role}:{}", action_key(&msg, role));
        crate::domains::ui::widgets::keyboard_action::keyboard_action_with_id(
            control,
            message(msg),
            scale,
            id,
        )
    } else {
        control.into()
    }
}
fn action_named<'a>(
    label: impl Into<String>,
    msg: Message,
    enabled: bool,
    primary: bool,
    scale: f32,
    id: String,
) -> Element<'a, DomainMessage> {
    let event = message(msg);
    let control = button(text(label.into()).size(14.0 * scale))
        .padding([7.0 * scale, 10.0 * scale])
        .on_press_maybe(enabled.then(|| event.clone()))
        .style(move |_, status| {
            let hot = matches!(
                status,
                button::Status::Hovered | button::Status::Pressed
            );
            button::Style {
                background: Some(
                    if primary && enabled { COPPER } else { TEAL }.into(),
                ),
                text_color: if !enabled {
                    MUTED.scale_alpha(0.72)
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
        });
    if enabled {
        crate::domains::ui::widgets::keyboard_action::keyboard_action_with_id(
            control, event, scale, id,
        )
    } else {
        control.into()
    }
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

/// Preferences apply to the next explicitly requested build.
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
    let primary = e.primary_profile();
    let available = enabled && primary.is_some();
    let primary_mode = Some(journal.pipeline.selector_profile) == primary;
    if e.pending().is_some()
        || e.preview.is_some()
        || journal.save.is_some()
        || journal.draft.is_some()
    {
        return None;
    }
    let label = if e.build_options_open {
        "Hide build options".to_owned()
    } else {
        format!("Build options · {} titles", journal.requested_count)
    };
    let toggle = action(label, Message::BuildOptions, true, false, scale);
    if !e.build_options_open {
        if !e.unavailable() {
            return Some(toggle);
        }
        let notice = if e.capabilities_loading {
            "Checking builder availability…"
        } else if e.capabilities_error.is_some() {
            "Couldn’t check builder availability."
        } else {
            "This server has no collection builder available."
        };
        return Some(
            row![
                text(notice).size(14.0 * scale).color(MUTED),
                action(
                    "Check again",
                    Message::RefreshModels,
                    !e.capabilities_loading,
                    false,
                    scale
                )
            ]
            .align_y(Alignment::Center)
            .spacing(10.0 * scale)
            .wrap()
            .into(),
        );
    }
    let mut controls = row![action(
        discovery_label(primary),
        Message::DiscoverPrimary,
        available,
        primary_mode,
        scale
    ),];
    if e.hosted_comparison_relevant()
        && e.comparison_available(DiscoveryComparisonProfile::Hosted)
    {
        controls = controls.push(action(
            format!(
                "Compare · {}",
                e.profiles
                    .iter()
                    .find(|profile| profile.id == "luna")
                    .map(|profile| profile.model.as_str())
                    .unwrap_or("configured model")
            ),
            Message::CompareHosted,
            e.comparison_ready(DiscoveryComparisonProfile::Hosted),
            false,
            scale,
        ));
    }
    controls = controls
        .push(action(
            if e.capabilities_loading {
                "Checking models…"
            } else {
                "Refresh models"
            },
            Message::RefreshModels,
            !e.capabilities_loading && !e.loading && !e.blocked,
            false,
            scale,
        ))
        .push(text("Titles").size(13.0 * scale).color(MUTED))
        .push(
            text_input("12", &journal.requested_count)
                .id("discovery-requested-count")
                .style(input_style)
                .size(14.0 * scale)
                .padding(6.0 * scale)
                .width(72.0 * scale)
                .on_input_maybe(enabled.then_some(|value| {
                    message(Message::RequestedCount(value))
                })),
        )
        .spacing(8.0 * scale)
        .align_y(Alignment::Center);
    {
        let options = &journal.pipeline;
        controls = controls.push(native_choice(
            check(options.classifier_enabled)
                .label("Check each title")
                .text_size(13.0 * scale)
                .on_toggle_maybe(enabled.then_some(|enabled| {
                    message(Message::Classifier(enabled))
                })),
            Message::Classifier(!options.classifier_enabled),
            enabled,
            "pipeline-classifier",
            scale,
        ));
    }
    let mut content = column![
        toggle,
        text("These settings apply to the next build.")
            .size(13.0 * scale)
            .color(MUTED),
        controls.wrap()
    ]
    .spacing(6.0 * scale);
    if let Some(error) = &e.capabilities_error {
        content = content.push(text(error).size(13.0 * scale).color(COPPER));
    } else if primary.is_none() {
        content = content.push(text("The builder is unavailable on this server. Refresh models to check again.")
            .size(13.0 * scale).color(MUTED));
    }
    if primary == Some(DiscoveryPipelineProfile::Hosted)
        && let Some(profile) =
            e.profiles.iter().find(|profile| profile.id == "luna")
    {
        content =
            content.push(text(&profile.model).size(13.0 * scale).color(MUTED));
    }
    Some(container(content).id("discovery-pipeline-controls").into())
}

pub fn interpretation(
    state: &State,
    scale: f32,
) -> Option<Element<'_, DomainMessage>> {
    interpretation_content(state, scale, true)
}

fn interpretation_disclosure<'a>(
    binding: &super::presentation::why::DisplayBinding,
    detail: super::presentation::interpretation::Detail,
    open: bool,
    scale: f32,
) -> Element<'a, DomainMessage> {
    use super::presentation::{self, interpretation::Detail};
    let (label, id) = match (detail, open) {
        (Detail::Criteria, false) => {
            ("Selection criteria", "exploration:interpretation-criteria")
        }
        (Detail::Criteria, true) => {
            ("Hide criteria", "exploration:interpretation-criteria")
        }
        (Detail::Evaluation, false) => (
            "Evaluation details",
            "exploration:interpretation-evaluation",
        ),
        (Detail::Evaluation, true) => (
            "Hide evaluation details",
            "exploration:interpretation-evaluation",
        ),
    };
    action_named(
        label,
        Message::Presentation(presentation::Message::Interpretation {
            binding: binding.clone(),
            detail,
            open: !open,
        }),
        true,
        false,
        scale,
        id.into(),
    )
}

fn interpretation_content(
    state: &State,
    scale: f32,
    editable: bool,
) -> Option<Element<'_, DomainMessage>> {
    use super::presentation::interpretation::{self as disclosure, Detail};
    let e = &state.domains.ui.state.exploration;
    let proposal = e.displayed()?.record.proposal.as_ref()?;
    let plan = proposal
        .query_plan
        .as_ref()
        .filter(|p| matches!(p.version, 1 | 2 | 3 | 4))?;
    let binding = disclosure::binding(state);
    let details = &e.presentation.interpretation;
    // A historical/unbound result retains its complete read-only information.
    let criteria_open = binding
        .as_ref()
        .is_none_or(|binding| details.is_open(binding, Detail::Criteria));
    let evaluation_open = binding
        .as_ref()
        .is_none_or(|binding| details.is_open(binding, Detail::Evaluation));
    let mut heading = row![].spacing(12.0 * scale).align_y(Alignment::Center);
    if let Some(binding) = &binding {
        if !proposal.coverage.complete
            || proposal.evaluation.as_ref().is_some_and(|e| !e.complete)
        {
            heading = heading
                .push(text("Partial results").size(14.0 * scale).color(COPPER));
        }
        heading = heading.push(interpretation_disclosure(
            binding,
            Detail::Criteria,
            criteria_open,
            scale,
        ));
    } else {
        heading = heading.push(
            text("Working interpretation")
                .size(if editable { 15.0 } else { 20.0 } * scale)
                .color(if editable { FOCUS } else { WHITE }),
        );
    }
    if editable {
        heading = heading.push(action(
            "Edit",
            Message::EditInterpretation,
            e.can_edit(),
            false,
            scale,
        ));
    }
    if let Some(binding) = &binding {
        heading = heading.push(interpretation_disclosure(
            binding,
            Detail::Evaluation,
            evaluation_open,
            scale,
        ));
    }
    let heading: Element<'_, DomainMessage> = if binding.is_some() {
        heading.wrap().into()
    } else {
        heading.into()
    };
    let mut content = column![].spacing(6.0 * scale);
    let summary = plan.assumptions.iter().find(|a| a.id == "summary");
    if let Some(summary) = summary {
        content = content.push(
            text(&summary.interpretation)
                .size(17.0 * scale)
                .color(WHITE),
        );
    }
    if let Some(last) = e.displayed()?.rule.steering.last() {
        content = content.push(
            text(format!("Last change · {}", last.instruction))
                .size(14.0 * scale)
                .color(MUTED),
        );
    }
    content = content.push(heading);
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
    if criteria_open && let Some(logic) = &plan.logic {
        content = content.push(
            text(format!(
                "Match logic: {}",
                plan_logic_label(&logic.expression, plan)
            ))
            .size(14.0 * scale)
            .color(FOCUS),
        );
    }
    if criteria_open {
        for criterion in &plan.semantic_criteria {
            content = content.push(
                text(&criterion.question).size(14.0 * scale).color(MUTED),
            );
        }
        for assumption in plan.assumptions.iter().filter(|a| a.id != "summary")
        {
            content = content.push(
                text(&assumption.interpretation)
                    .size(14.0 * scale)
                    .color(MUTED),
            );
        }
    }
    for conflict in &plan.conflicts {
        content = content.push(text(conflict).size(14.0 * scale).color(COPPER));
    }
    if binding.is_some() && evaluation_open {
        content = content.push(
            text(format!(
                "{} scanned · {} eligible · {} considered",
                proposal.coverage.scanned_works,
                proposal.coverage.eligible_works,
                proposal.coverage.candidate_works,
            ))
            .size(13.0 * scale)
            .color(MUTED),
        );
    }
    if evaluation_open && let Some(evaluation) = &proposal.evaluation {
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

fn plan_logic_label(
    expression: &ferrex_core::query::discovery_logic::DiscoveryPlanExpression,
    plan: &ferrex_core::api::types::semantic_discovery::DiscoveryQueryPlan,
) -> String {
    use ferrex_core::query::discovery_logic::DiscoveryPlanExpression as Expression;
    match expression {
        Expression::All { expressions } | Expression::Any { expressions } => {
            let separator = if matches!(expression, Expression::All { .. }) {
                " AND "
            } else {
                " OR "
            };
            format!(
                "({})",
                expressions
                    .iter()
                    .map(|expression| plan_logic_label(expression, plan))
                    .collect::<Vec<_>>()
                    .join(separator)
            )
        }
        Expression::Not { expression } => {
            format!("NOT ({})", plan_logic_label(expression, plan))
        }
        Expression::Criterion { id } => plan
            .semantic_criteria
            .iter()
            .find(|criterion| &criterion.id == id)
            .map(|criterion| criterion.question.clone())
            .unwrap_or_else(|| "Title requirement".into()),
        Expression::Filter { id } => plan
            .logic
            .as_ref()
            .and_then(|logic| {
                logic
                    .clause_mappings
                    .iter()
                    .find(|mapping| mapping.filter_ids.contains(id))
            })
            .map(|mapping| format!("Catalog: {}", mapping.clause))
            .unwrap_or_else(|| "Catalog condition".into()),
    }
}

/// The section follows the displayed result's picks, including read-only previews.
pub fn considered(
    state: &State,
    scale: f32,
) -> Option<Element<'_, DomainMessage>> {
    let e = &state.domains.ui.state.exploration;
    e.journal.as_ref()?;
    if !is_showing(state)
        || e.displayed()?
            .record
            .proposal
            .as_ref()?
            .evaluation
            .as_ref()?
            .evaluated_count
            == 0
    {
        return None;
    }
    let mut content = column![
        iced::widget::rule::horizontal(1).style(|_| {
            iced::widget::rule::Style {
                color: MUTED.scale_alpha(0.25),
                radius: 0.0.into(),
                fill_mode: iced::widget::rule::FillMode::Full,
                snap: true,
            }
        }),
        text("Also considered").size(14.0 * scale).color(MUTED),
    ]
    .spacing(10.0 * scale);
    if e.displayed_considered_loading() {
        content = content.push(
            text("Loading considered titles…")
                .size(14.0 * scale)
                .color(MUTED),
        );
    }
    if e.displayed_considered_page().is_some() {
        let visible = e.displayed_considered_results().iter().any(|(id, _)| {
            !e.displayed_considered_excludes(*id)
                && crate::domains::search::types::SearchMediaTab::for_id(*id)
                    == state.domains.search.state.media_tab
        });
        if !visible && !e.displayed_considered_loading() {
            content = content.push(
                text("No other considered titles on this page.")
                    .size(14.0 * scale)
                    .color(MUTED),
            );
        }
    } else if !e.displayed_considered_loading() {
        content = content.push(action(
            "Retry loading titles",
            Message::BrowseConsidered(e.displayed_considered_cursor()),
            e.can_browse_considered(),
            false,
            scale,
        ));
    }
    Some(container(content).id("discovery-considered-pool").into())
}

pub fn considered_navigation(
    state: &State,
    scale: f32,
) -> Option<Element<'_, DomainMessage>> {
    let e = &state.domains.ui.state.exploration;
    let page = e.displayed_considered_page()?;
    let visible = e.displayed_considered_results().iter().any(|(id, _)| {
        !e.displayed_considered_excludes(*id)
            && crate::domains::search::types::SearchMediaTab::for_id(*id)
                == state.domains.search.state.media_tab
    });
    let mut navigation = row![
        action("Add visible titles", Message::AddConsideredPage, visible && e.can_edit() && !e.displayed_considered_loading(), false, scale),
        action("Relevance", Message::ConsideredSort(ferrex_core::api::types::semantic_discovery::DiscoveryConsideredSort::Relevance), !e.displayed_considered_loading() && e.can_browse_considered(), e.displayed_considered_sort() == ferrex_core::api::types::semantic_discovery::DiscoveryConsideredSort::Relevance, scale),
        action("Title", Message::ConsideredSort(ferrex_core::api::types::semantic_discovery::DiscoveryConsideredSort::Title), !e.displayed_considered_loading() && e.can_browse_considered(), e.displayed_considered_sort() == ferrex_core::api::types::semantic_discovery::DiscoveryConsideredSort::Title, scale),
        action("Year", Message::ConsideredSort(ferrex_core::api::types::semantic_discovery::DiscoveryConsideredSort::Year), !e.displayed_considered_loading() && e.can_browse_considered(), e.displayed_considered_sort() == ferrex_core::api::types::semantic_discovery::DiscoveryConsideredSort::Year, scale),
    ].spacing(8.0 * scale);
    if !e.displayed_considered_history().is_empty()
        || page.next_cursor.is_some()
    {
        navigation = navigation
            .push(action(
                "Previous alternatives",
                Message::PreviousConsidered,
                !e.displayed_considered_loading()
                    && !e.displayed_considered_history().is_empty()
                    && e.can_browse_considered(),
                false,
                scale,
            ))
            .push(action(
                "Next alternatives",
                Message::BrowseConsidered(page.next_cursor.clone()),
                !e.displayed_considered_loading()
                    && page.next_cursor.is_some()
                    && e.can_browse_considered(),
                false,
                scale,
            ));
    }
    Some(navigation.wrap().into())
}

pub fn considered_confidence(
    state: &State,
    id: MediaID,
    scale: f32,
) -> Element<'_, DomainMessage> {
    let item = state
        .domains
        .ui
        .state
        .exploration
        .displayed_considered_card(id);
    use super::presentation::why as explanation;
    // The numeric estimate must agree with the explanation for this exact
    // proposal, plan, evidence revision and title, including in a preview.
    let probability =
        explanation::target(state, id).as_ref().and_then(|target| {
            explanation::evidence_for_target(state, target)?.estimated_fit
        });
    let label = if let Some(item) = item.filter(|item| item.deterministic_match)
    {
        if item.matched_filter_facts.is_empty() {
            "Matches catalog conditions".into()
        } else {
            format!("Matched facts · {}", item.matched_filter_facts.join(" · "))
        }
    } else {
        probability
            .map(|p| format!("Model estimate · {:.0}% fit", p * 100.0))
            .unwrap_or_else(|| "No fit estimate".into())
    };

    container(text(label).size(13.0 * scale).color(FOCUS))
        .id(iced::widget::Id::from(format!(
            "considered-confidence:{id}"
        )))
        .into()
}

pub fn considered_actions(
    state: &State,
    id: MediaID,
    scale: f32,
) -> Element<'_, DomainMessage> {
    let e = &state.domains.ui.state.exploration;
    if e.preview.is_some() {
        return container(action(
            "Add to review",
            Message::AddConsidered(id),
            false,
            false,
            scale,
        ))
        .id(iced::widget::Id::from(format!("considered-add:{id}")))
        .into();
    }
    let Some(journal) = &e.journal else {
        return column![].into();
    };
    let added = journal.save.as_ref().map_or_else(
        || journal.additions.contains(&id),
        |save| save.reviewed.contains(&id),
    );
    let label = match (journal.save.is_some(), added) {
        (true, true) => "Remove from save",
        (true, false) => "Add to save",
        (false, true) => "Remove addition",
        (false, false) => "Add to review",
    };
    let mut actions = row![
        container(action(
            label,
            Message::AddConsidered(id),
            e.can_edit() && !e.is_excluded(id),
            added,
            scale
        ))
        .id(iced::widget::Id::from(format!("considered-add:{id}")))
    ]
    .spacing(8.0 * scale);
    if journal.additions.contains(&id) && journal.save.is_none() {
        actions = actions.push(card_actions(state, id, scale));
    }
    actions.wrap().into()
}
pub fn is_showing(state: &State) -> bool {
    let e = &state.domains.ui.state.exploration;
    state.domains.search.state.discovery.as_ref().map(|p| p.id)
        == e.displayed().map(|op| op.record.proposal_id)
        && e.displayed().is_some()
}

pub(super) fn progress_visible(state: &State) -> bool {
    let e = &state.domains.ui.state.exploration;
    !state.domains.ui.state.search_sessions.confirm_clear
        && !state.domains.ui.state.collection_save.visible
        && !state.domains.ui.state.tenfoot_shell.confirm_sign_out
        && state.domains.search.state.presentation.is_open()
        && (matches!(state.domains.ui.state.view, crate::domains::ui::types::ViewState::Search(route)
            if route.session() == Some(state.domains.ui.state.search_sessions.active))
            || (state.interface_mode.is_tenfoot()
                && state.domains.search.state.presentation.is_overlay()
                && !matches!(
                    state.domains.ui.state.view,
                    crate::domains::ui::types::ViewState::Search(
                        crate::domains::ui::search_sessions::Route::History
                    )
                )))
        && (is_showing(state)
            || ((e.pending().is_some() || e.failed_attempt().is_some())
                && e.view_generation
                    == Some(state.domains.search.state.generation)))
}

fn pending_heading(
    state: &State,
    scale: f32,
) -> Option<Element<'_, DomainMessage>> {
    let e = &state.domains.ui.state.exploration;
    let pending = e.pending()?;
    let label = if pending.cancel_requested {
        "Cancelling…"
    } else {
        match &pending.command {
            Command::Discover(_) => "Building your draft…",
            Command::Refine(request) if request.continue_evaluation => {
                "Reviewing more titles…"
            }
            Command::Refine(_) => "Refining…",
            Command::Compare(request) => match request.profile {
                DiscoveryComparisonProfile::Local => "Comparing Local…",
                DiscoveryComparisonProfile::Hosted => {
                    "Comparing configured model…"
                }
            },
            Command::Create(_) => "Saving collection…",
        }
    };
    let mut line = row![
        text(if e.busy {
            label
        } else {
            "Request needs attention"
        })
        .size(
            if matches!(pending.command, Command::Create(_)) {
                14.0
            } else {
                20.0
            } * scale
        )
        .color(MUTED)
    ]
    .spacing(10.0 * scale)
    .align_y(Alignment::Center);
    if let Some(total) = progress::total(state, scale) {
        line = line.push(total);
    }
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
        line = line.push(action("Cancel", Message::Cancel, true, false, scale));
    }
    Some(line.wrap().into())
}

pub fn status(state: &State, scale: f32) -> Option<Element<'_, DomainMessage>> {
    let e = &state.domains.ui.state.exploration;
    if e.current.is_none()
        && e.pending().is_none()
        && e.error.is_none()
        && e.failed_attempt().is_none()
    {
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
    if e.quarantined.is_some() {
        content = content.push(action(
            "Check saved request status",
            Message::CheckStatus,
            !e.loading,
            false,
            scale,
        ));
    } else if e.blocked {
        content = content.push(action(
            "Try restoring again",
            Message::RetryRestore,
            !e.loading,
            false,
            scale,
        ));
    } else if e.pending().is_some() {
        if let Some(strip) = progress::strip(state, scale) {
            content = content.push(strip);
        } else if let Some(heading) = pending_heading(state, scale) {
            content = content.push(heading);
        }
    } else if let Some(failed) = e.failed_attempt() {
        content = content.push(
            text(if matches!(failed.command, Command::Discover(_)) {
                "Build stopped"
            } else {
                "Update stopped"
            })
            .size(16.0 * scale)
            .color(WHITE),
        );
        let reason = e
            .failed_operation
            .as_ref()
            .and_then(|op| op.record.failure.as_ref())
            .map(|failure| failure.message.as_str())
            .unwrap_or("The server did not provide a detailed reason.");
        content = content.push(
            container(text(reason).size(14.0 * scale).color(COPPER))
                .id("exploration-failure-reason"),
        );
        if e.current.is_some() {
            content = content.push(
                text(
                    "Your previous results and decisions are still available.",
                )
                .size(13.0 * scale)
                .color(MUTED),
            );
        }
        if let Command::Discover(request) = &failed.command {
            content = content.push(
                text(format!("Request: {}", request.prompt))
                    .size(13.0 * scale)
                    .color(MUTED),
            );
        }
        let retry_available = e.failed_retry_available();
        let primary_retry = e.failed_primary_retry_available();
        let mut actions = row![].spacing(8.0 * scale);
        if retry_available {
            actions = actions.push(
                container(action(
                    "Try again",
                    Message::RetryFailed,
                    true,
                    true,
                    scale,
                ))
                .id("exploration-retry-failed"),
            );
        }
        if primary_retry {
            actions = actions.push(
                container(action(
                    match e.failed_primary_profile() {
                        Some(DiscoveryPipelineProfile::Hosted) => {
                            "Try with configured model"
                        }
                        Some(DiscoveryPipelineProfile::Super) => {
                            "Try with Super"
                        }
                        _ => "Try again",
                    },
                    Message::RetryFailedWithPrimary,
                    true,
                    !retry_available,
                    scale,
                ))
                .id("exploration-retry-failed-primary"),
            );
        }
        if matches!(failed.command, Command::Discover(_) | Command::Refine(_)) {
            actions = actions.push(
                container(action(
                    "Edit request",
                    Message::EditFailed,
                    e.failed_actions_ready(),
                    !retry_available && !primary_retry,
                    scale,
                ))
                .id("exploration-edit-failed"),
            );
        }
        actions = actions.push(
            container(action(
                "Check status",
                Message::CheckFailed,
                e.failed_actions_ready(),
                false,
                scale,
            ))
            .id("exploration-check-failed"),
        );
        if e.failed_operation.is_some() {
            actions = actions.push(
                container(action(
                    if e.failure_details_open {
                        "Hide details"
                    } else {
                        "Details"
                    },
                    Message::FailureDetails,
                    true,
                    false,
                    scale,
                ))
                .id("exploration-failure-details"),
            );
        }
        content = content.push(actions.wrap());
        if let Some(prompt) = failed.edited_prompt.as_ref() {
            let changed = matches!(&failed.command, Command::Discover(request) if !prompt.trim().is_empty() && prompt.trim() != request.prompt.trim());
            let input = crate::common::editable_input::editable(
                text_input("Describe what you want to watch", prompt)
                    .id("exploration-failed-prompt")
                    .style(input_style)
                    .size(16.0 * scale)
                    .font(iced::Font::with_name("Inter"))
                    .padding(9.0 * scale)
                    .on_input(|value| message(Message::FailedPrompt(value))),
                prompt,
                iced::widget::Id::from("exploration-failed-prompt"),
            );
            content = content.push(
                container(
                    column![
                        input,
                        row![
                            action(
                                discovery_label(
                                    if e.failed_command_available(
                                        &failed.command
                                    ) {
                                        match &failed.command {
                                            Command::Discover(request) => Some(
                                                request
                                                    .pipeline
                                                    .selector_profile,
                                            ),
                                            _ => None,
                                        }
                                    } else {
                                        e.failed_primary_profile()
                                    }
                                ),
                                Message::SubmitEditedFailed,
                                changed
                                    && e.failed_actions_ready()
                                    && (e.failed_command_available(
                                        &failed.command
                                    ) || e
                                        .failed_primary_profile()
                                        .is_some()),
                                true,
                                scale
                            ),
                            action(
                                "Cancel edit",
                                Message::CancelFailedEdit,
                                e.failed_actions_ready(),
                                false,
                                scale
                            ),
                        ]
                        .spacing(8.0 * scale)
                    ]
                    .spacing(8.0 * scale),
                )
                .id("exploration-failed-editor"),
            );
        }
        if e.failure_details_open
            && let Some(operation) = e.failed_operation.as_ref()
        {
            if let Some(failure) = operation.record.failure.as_ref() {
                let mut details =
                    format!("Phase: {}", failure_phase(failure.stage));
                if let Some(reason) = failure.reason {
                    // Only the closed server-owned enum enters diagnostics.
                    if let Ok(serde_json::Value::String(code)) =
                        serde_json::to_value(reason)
                    {
                        details.push_str(&format!("\nReason: {code}"));
                    }
                }
                if let Some(provider) =
                    failure.details.provider_failure.as_ref()
                    && let (
                        Ok(serde_json::Value::String(name)),
                        Ok(serde_json::Value::String(category)),
                    ) = (
                        serde_json::to_value(provider.provider),
                        serde_json::to_value(provider.category),
                    )
                {
                    details.push_str(&format!(
                        "\nProvider: {name} · {category} · Attempts: {}",
                        provider.attempts
                    ));
                }
                if let Some(repairs) = failure.details.validation_repairs {
                    details
                        .push_str(&format!("\nValidation repairs: {repairs}"));
                }
                if let Some(calls) = failure.details.model_dispatches {
                    details.push_str(&format!(" · Model calls: {calls}"));
                }
                if let Some(count) = failure.details.missing_clause_mappings {
                    details
                        .push_str(&format!("\nUnmapped conditions: {count}"));
                }
                if let Some(count) = failure.details.unused_predicates {
                    details.push_str(&format!(" · Unused conditions: {count}"));
                }
                if let Some(count) = failure.details.unknown_predicates {
                    details
                        .push_str(&format!(" · Undefined conditions: {count}"));
                }
                if let Some(count) = failure.details.unresolved_entities {
                    details
                        .push_str(&format!("\nUnverified identities: {count}"));
                }
                if let Some(count) = failure.details.unbound_filters {
                    details
                        .push_str(&format!(" · Unverified filters: {count}"));
                }
                if let Some(cap) = failure.details.max_output_tokens {
                    details
                        .push_str(&format!(" · response limit {cap} tokens"));
                }
                if failure.details.provider_failure.is_none()
                    && let Some(attempts) = failure.details.attempts
                {
                    details
                        .push_str(&format!(" · Provider attempts: {attempts}"));
                }
                if let Some(tokens) = failure.details.prompt_tokens {
                    details.push_str(&format!("\nPrompt tokens: {tokens}"));
                }
                if let Some(tokens) = failure.details.completion_tokens {
                    details.push_str(&format!(" · response tokens: {tokens}"));
                }
                content = content.push(
                    container(text(details).size(13.0 * scale).color(MUTED))
                        .id("exploration-failure-diagnostic"),
                );
            }
            content = content.push(
                text(format!("Run: {}", operation.record.run_id))
                    .size(13.0 * scale)
                    .color(MUTED),
            );
        }
    } else if e.preview.is_some() && is_showing(state) {
        content = content.push(
            row![
                text("Review updated picks").size(16.0 * scale),
                action("Apply", Message::Apply, true, true, scale),
                action("Cancel", Message::Cancel, true, false, scale)
            ]
            .spacing(10.0 * scale)
            .align_y(Alignment::Center),
        );
        content = content.push(
            text("Apply these picks to update the draft.")
                .size(13.0 * scale)
                .color(MUTED),
        );
    } else if e.current.is_some() && !is_showing(state) {
        content = content.push(action(
            if e.preview.is_some() {
                "Review refinement"
            } else {
                "Resume draft"
            },
            Message::Resume,
            true,
            false,
            scale,
        ));
    }
    if e.pending().is_none()
        && let Some(progress) = progress::strip(state, scale)
    {
        content = content.push(progress);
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
                crate::domains::ui::widgets::keyboard_action::keyboard_action_with_id(
                    button(text("Open collection").size(14.0 * scale)).on_press(DomainMessage::Ui(UiShellMessage::ViewCollection(receipt.collection_id).into())),
                    DomainMessage::Ui(UiShellMessage::ViewCollection(receipt.collection_id).into()),scale,format!("exploration-open-collection:{}",receipt.collection_id)),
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
    if let Some(save) =
        e.journal.as_ref().and_then(|journal| journal.save.as_ref())
    {
        let included = save.reviewed.contains(&id);
        return action(
            if included {
                "✓ Included in save"
            } else {
                "Include in save"
            },
            Message::SaveMember(id),
            enabled && !e.is_excluded(id),
            included,
            scale,
        );
    }
    let mut actions = row![
        container(action(
            if e.is_kept(id) { "✓ Locked" } else { "Lock" },
            Message::Keep(id),
            enabled,
            e.is_kept(id),
            scale
        ))
        .id(iced::widget::Id::from(format!("exploration-keep:{id}"))),
        action("Refine", Message::Refine(Some(id)), enabled, false, scale),
        action(
            "Remove",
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
        .is_some_and(|c| {
            c.uncertain == Some(true)
                && e.displayed()
                    .and_then(|op| op.record.proposal.as_ref())
                    .is_some_and(|p| p.selection_contract_version != Some(5))
        })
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
            enabled && !e.is_kept(id),
            e.is_selected(id),
            scale,
        ));
    }
    actions.wrap().into()
}

pub fn shelf(state: &State, scale: f32) -> Option<Element<'_, DomainMessage>> {
    shelf_with_limit(state, scale, None)
}

/// The couch pane supplies its actual remaining height; text and actions keep
/// their native scale while the same context scroll owns all Keep controls.
pub fn shelf_bounded(
    state: &State,
    scale: f32,
    height: f32,
) -> Option<Element<'_, DomainMessage>> {
    shelf_with_limit(state, scale, Some(height))
}

fn shelf_with_limit(
    state: &State,
    scale: f32,
    height: Option<f32>,
) -> Option<Element<'_, DomainMessage>> {
    if !is_showing(state) {
        return None;
    }
    let e = &state.domains.ui.state.exploration;
    let journal = e.journal.as_ref()?;
    // Saving owns its own membership, pins, name and confirmation. A second
    // Review button could reset edits or obscure the active form on a short screen.
    if journal.save.is_some() {
        return None;
    }
    let mut content = column![].spacing(8.0 * scale);
    let mut kept = row![
        text(format!("Locked · {}", journal.keeps.len()))
            .size(15.0 * scale)
            .color(WHITE)
    ]
    .spacing(8.0 * scale)
    .align_y(Alignment::Center);
    for id in &journal.keeps {
        kept = kept.push(action_named(
            format!("{} ×", choice_title(state, *id)),
            Message::Keep(*id),
            e.can_edit(),
            false,
            scale,
            format!("exploration-kept-summary:{id}"),
        ));
    }
    if !journal.keeps.is_empty() {
        content = content.push(kept.wrap());
    }
    let included = super::included_ids(e).count();
    let mut actions = row![
        text(if included == 0 {
            "No picks left".to_owned()
        } else {
            format!("{included} in draft")
        })
        .size(15.0 * scale)
        .color(if included == 0 { COPPER } else { WHITE }),
        action(
            "Refine picks",
            Message::Refine(None),
            e.can_edit(),
            false,
            scale
        ),
        action(
            "Review & save",
            Message::ReviewSave,
            e.can_edit() && included > 0,
            true,
            scale
        )
    ]
    .spacing(10.0 * scale)
    .align_y(Alignment::Center);
    if e.current
        .as_ref()
        .and_then(|op| op.record.proposal.as_ref())
        .is_some_and(|p| p.evaluation.is_some())
        && !journal.additions.is_empty()
    {
        actions = actions.push(
            text(format!("{} added", journal.additions.len()))
                .size(14.0 * scale)
                .color(FOCUS),
        );
    }
    if e.profiles.iter().any(|p| p.id == "local") {
        actions = actions.push(action(
            "Compare Local",
            Message::CompareLocal,
            e.comparison_ready(DiscoveryComparisonProfile::Local),
            false,
            scale,
        ));
    }
    if e.can_continue() {
        actions = actions.push(action(
            "Review more titles",
            Message::Continue,
            true,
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
            row![text("Removed").size(13.0 * scale).color(MUTED)]
                .spacing(8.0 * scale)
                .align_y(Alignment::Center);
        for id in undoable {
            excluded = excluded.push(action(
                format!("Restore · {}", choice_title(state, *id)),
                Message::Exclude(*id),
                e.can_edit(),
                false,
                scale,
            ));
        }
        content = content.push(excluded.wrap());
    }
    Some(
        container(
            scrollable(content)
                .id("exploration-context-scroll")
                .height(Length::Shrink),
        )
        .max_height(height.unwrap_or(144.0 * scale))
        .padding(if height.is_some() {
            6.0 * scale
        } else {
            12.0 * scale
        })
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
    let content = inspector_content(state, scale)?;
    Some(
        container(
            scrollable(content)
                .id("exploration-inspector-scroll")
                .height(Length::Fill),
        )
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
fn inspector_content(
    state: &State,
    scale: f32,
) -> Option<iced::widget::Column<'_, DomainMessage>> {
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
            .push(text("Save collection").size(20.0 * scale).color(WHITE));
        content = content.push(crate::common::editable_input::editable(
            text_input("Collection name", &save.title)
                .id(SAVE_TITLE_INPUT)
                .style(input_style)
                .size(16.0 * scale)
                .font(iced::Font::with_name("Inter"))
                .padding(9.0 * scale)
                .on_input(|v| message(Message::SaveTitle(v))),
            &save.title,
            iced::widget::Id::from(SAVE_TITLE_INPUT),
        ));
        content = content.push(
            text(format!(
                "{} {} · Private collection",
                save.reviewed.len(),
                if save.reviewed.len() == 1 {
                    "title"
                } else {
                    "titles"
                }
            ))
            .size(14.0 * scale)
            .color(MUTED),
        );
        for choice in choices
            .iter()
            .filter(|c| !journal.excluded.contains(&c.media_id))
        {
            let id = choice.media_id;
            let reviewed = save.reviewed.contains(&id);
            content = content.push(
                column![
                    native_choice(
                        check(reviewed)
                            .label(choice.title.clone())
                            .text_size(14.0 * scale)
                            .on_toggle_maybe(enabled.then_some(move |_| {
                                message(Message::SaveMember(id))
                            })),
                        Message::SaveMember(id),
                        enabled,
                        "save-choice",
                        scale
                    ),
                    native_choice(
                        check(save.pinned.contains(&id))
                            .label("Pin through refreshes")
                            .text_size(13.0 * scale)
                            .on_toggle_maybe((enabled && reviewed).then_some(
                                move |_| message(Message::SavePin(id))
                            )),
                        Message::SavePin(id),
                        enabled && reviewed,
                        "save-pin",
                        scale
                    ),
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
                    native_choice(
                        check(reviewed)
                            .label(format!(
                                "{} · added",
                                choice_title(state, id)
                            ))
                            .text_size(14.0 * scale)
                            .on_toggle_maybe(enabled.then_some(move |_| {
                                message(Message::SaveMember(id))
                            })),
                        Message::SaveMember(id),
                        enabled,
                        "save-addition",
                        scale
                    ),
                    native_choice(
                        check(save.pinned.contains(&id))
                            .label("Pin through refreshes")
                            .text_size(13.0 * scale)
                            .on_toggle_maybe((enabled && reviewed).then_some(
                                move |_| message(Message::SavePin(id))
                            )),
                        Message::SavePin(id),
                        enabled && reviewed,
                        "save-addition-pin",
                        scale
                    ),
                ]
                .spacing(5.0 * scale),
            );
        }
        content = content.push(
            text("How titles are chosen")
                .size(15.0 * scale)
                .color(WHITE),
        );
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
        if !save.automatic {
            content = content.push(text("Refresh manually from Collections. Pinned titles stay in the collection when you refresh it.").size(13.0 * scale).color(MUTED));
        } else {
            // Older drafts can contain a schedule. Current proposals only
            // support manual refresh.
            content = content.push(action(
                "Switch to manual refresh",
                Message::Automatic(false),
                enabled,
                false,
                scale,
            ));
        }
        if current.rule.use_watch_history {
            content = content.push(text("Build a draft without watch history to save a live collection.").size(14.0 * scale).color(MUTED));
        }
        content = content.push(
            row![
                container(action(
                    "Create collection",
                    Message::Create,
                    enabled
                        && !save.title.trim().is_empty()
                        && !save.automatic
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
                content =
                    content.push(crate::common::editable_input::editable(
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
                        quality,
                        iced::widget::Id::from(QUALITY_INPUT),
                    ));
            }
        } else {
            content = content
                .push(text("Current picks").size(16.0 * scale).color(WHITE));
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
        // A remote user pressing Return in the empty editor needs the
        // keyboard. Keep Return as submit once there is a direction to send.
        use crate::domains::ui::shell_ui::search_keyboard as keyboard;
        let submit = if draft.instruction.trim().is_empty() {
            keyboard::capture(state, keyboard::Field::Instruction)
                .map(|token| keyboard::message(keyboard::Message::Open(token)))
        } else {
            Some(message(Message::SubmitRefinement))
        };
        content = content.push(crate::common::editable_input::editable(
            text_input("What should change?", &draft.instruction)
                .id(REFINEMENT_INPUT)
                .style(input_style)
                .size(15.0 * scale)
                .padding(9.0 * scale)
                .font(iced::Font::with_name("Inter"))
                .on_input(|v| message(Message::Instruction(v)))
                .on_submit_maybe(submit),
            &draft.instruction,
            iced::widget::Id::from(REFINEMENT_INPUT),
        ));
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
                content = content.push(native_choice(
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
                    Message::Select(id),
                    enabled && !e.is_kept(id),
                    "refine-choice",
                    scale,
                ));
            }
            for id in journal.additions.iter().filter(|id| {
                !choices.iter().any(|choice| choice.media_id == **id)
            }) {
                let id = *id;
                content = content.push(native_choice(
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
                    Message::Select(id),
                    enabled && !e.is_kept(id),
                    "refine-addition",
                    scale,
                ));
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
    Some(content)
}
