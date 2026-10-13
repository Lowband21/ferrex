//! Full-width approved interpretation/scoped refinement without a side column.
use super::{MUTED, inspector_content, interpretation_content};
use crate::{common::messages::DomainMessage, state::State};
use iced::{
    Color, Element, Length,
    widget::{Space, column, container},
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
    let journal = state.domains.ui.state.exploration.journal.as_ref()?;
    let mut body = column![].spacing(20.0 * scale).width(Length::Fill);
    // Exact Edit/Review/Run is added only with the released typed-plan adapter.
    // The old prose-replanning action cannot stand in for exact interpretation.
    if let Some(interpretation) = interpretation_content(state, scale, false) {
        body = body.push(interpretation);
    }
    if journal.draft.is_some() && journal.save.is_none() {
        body = body.push(inspector_content(state, scale)?);
    }
    let rule = container(Space::new().height(scale))
        .width(Length::Fill)
        .style(|_| container::Style {
            background: Some(Color::from_rgb8(56, 80, 90).into()),
            ..Default::default()
        });
    Some(
        container(column![body, rule].spacing(20.0 * scale))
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
