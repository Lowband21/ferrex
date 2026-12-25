//! Full-width approved interpretation/scoped refinement without a side column.
use super::{
    MUTED, Message, REFINEMENT_INPUT, action, input_style, inspector_content,
    interpretation_content, message, text,
};
use crate::{common::messages::DomainMessage, state::State};
use iced::{
    Alignment, Color, Element, Length,
    widget::{Space, column, container, row, text_input},
};

/// Foundation substitutes this for the old interpretation and Refine inspector
/// in the approved desktop branch. Save remains the existing new-Live flow.
pub fn inline_review(
    state: &State,
    scale: f32,
) -> Option<Element<'_, DomainMessage>> {
    if state.interface_mode.is_tenfoot() || !super::is_showing(state) {
        return None;
    }
    let e = &state.domains.ui.state.exploration;
    let journal = e.journal.as_ref()?;
    if journal.save.is_some() {
        return None;
    }
    let mut body = column![].spacing(10.0 * scale).width(Length::Fill);
    if journal.draft.is_none() && e.can_edit() {
        body = body.push(text("Lock favorites for the next refinement. Remove any titles you don’t want to save.")
            .size(14.0 * scale).color(MUTED));
    }
    if let Some(interpretation) = interpretation_content(state, scale, false) {
        body = body.push(interpretation);
    }
    if e.can_edit() {
        if e.current.as_ref()?.rule.steering.len() >= 8 {
            body = body.push(
                text("Start a new draft to make more changes.")
                    .size(14.0 * scale)
                    .color(MUTED),
            );
        } else if journal.draft.as_ref().is_some_and(|d| !d.is_follow_up()) {
            body = body.push(inspector_content(state, scale)?);
        } else {
            let request_id = e.current.as_ref()?.request_id;
            let value = journal
                .draft
                .as_ref()
                .map_or("", |d| d.instruction.as_str());
            let ready = !value.trim().is_empty();
            let field = crate::common::editable_input::editable(
                text_input("What should change?", value)
                    .id(REFINEMENT_INPUT)
                    .style(input_style)
                    .size(15.0 * scale)
                    .padding(9.0 * scale)
                    .font(iced::Font::with_name("Inter"))
                    .on_input(move |instruction| {
                        message(Message::FollowUp {
                            request_id,
                            instruction,
                        })
                    })
                    .on_submit_maybe(
                        ready.then(|| message(Message::SubmitRefinement)),
                    ),
                value,
                iced::widget::Id::from(REFINEMENT_INPUT),
            );
            let line = row![
                field,
                container(action(
                    "Preview picks",
                    Message::SubmitRefinement,
                    ready,
                    true,
                    scale
                ))
                .id("exploration-preview")
            ]
            .align_y(Alignment::Center)
            .spacing(10.0 * scale);
            let mut form = column![line].spacing(6.0 * scale);
            if journal.draft.is_some() {
                form = form.push(
                    row![
                        text("Locked picks stay in the draft.")
                            .size(13.0 * scale)
                            .color(MUTED),
                        action(
                            "Change selected titles",
                            Message::SelectionScope(true),
                            true,
                            false,
                            scale
                        ),
                        action(
                            "Clear",
                            Message::CloseRefine,
                            true,
                            false,
                            scale
                        ),
                    ]
                    .spacing(8.0 * scale)
                    .align_y(Alignment::Center)
                    .wrap(),
                );
            }
            body = body.push(form);
        }
    }
    let rule = container(Space::new().height(scale))
        .width(Length::Fill)
        .style(|_| container::Style {
            background: Some(Color::from_rgb8(56, 80, 90).into()),
            ..Default::default()
        });
    Some(
        container(column![body, rule].spacing(10.0 * scale))
            .padding([12.0 * scale, 0.0])
            .width(Length::Fill)
            .id("discovery-inline-review")
            .style(move |_| container::Style {
                text_color: Some(MUTED),
                ..Default::default()
            })
            .into(),
    )
}
